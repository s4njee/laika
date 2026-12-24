use std::sync::atomic::AtomicBool;
use windows::{
    Win32::{
        Foundation::{GlobalFree, HWND},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DEVMODEW, DIB_RGB_COLORS, DM_ORIENTATION,
            DM_PAPERSIZE, DMORIENT_LANDSCAPE, DMORIENT_PORTRAIT, DMPAPER_A3, DMPAPER_A4,
            DMPAPER_LEGAL, DMPAPER_LETTER, DeleteDC, GDI_ERROR, GetDeviceCaps, HALFTONE, HDC,
            HORZRES, LOGPIXELSX, LOGPIXELSY, PHYSICALHEIGHT, PHYSICALOFFSETX, PHYSICALOFFSETY,
            PHYSICALWIDTH, SRCCOPY, SetStretchBltMode, StretchDIBits, VERTRES,
        },
        Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage},
        System::Memory::{GlobalLock, GlobalUnlock},
        UI::Controls::Dialogs::{
            CommDlgExtendedError, PD_HIDEPRINTTOFILE, PD_NOSELECTION, PD_PAGENUMS, PD_RETURNDC,
            PD_RETURNDEFAULT, PD_USEDEVMODECOPIESANDCOLLATE, PRINTDLGW, PrintDlgW,
        },
    },
    core::w,
};

use crate::printing::{DPI, Job, Paper, check_cancel};

struct Dialog(PRINTDLGW);

impl Drop for Dialog {
    fn drop(&mut self) {
        // SAFETY: PrintDlg transfers ownership of these settings handles and its DC.
        unsafe {
            if !self.0.hDevMode.is_invalid() {
                let _ = GlobalFree(Some(self.0.hDevMode));
            }
            if !self.0.hDevNames.is_invalid() {
                let _ = GlobalFree(Some(self.0.hDevNames));
            }
            if !self.0.hDC.is_invalid() {
                let _ = DeleteDC(self.0.hDC);
            }
        }
    }
}

pub(super) fn print(job: &Job, parent: usize, cancel: &AtomicBool) -> Result<bool, String> {
    let pages = job.pages().min(u16::MAX as usize) as u16;
    let mut dialog = Dialog(PRINTDLGW {
        lStructSize: std::mem::size_of::<PRINTDLGW>() as u32,
        hwndOwner: HWND(parent as *mut _),
        Flags: PD_RETURNDEFAULT,
        ..Default::default()
    });
    // SAFETY: the dialog struct owns native handles and all printer access stays on this worker.
    unsafe {
        if PrintDlgW(&mut dialog.0).as_bool() {
            let mode = GlobalLock(dialog.0.hDevMode).cast::<DEVMODEW>();
            if let Some(mode) = mode.as_mut() {
                mode.dmFields |= DM_ORIENTATION | DM_PAPERSIZE;
                let page = &mut mode.Anonymous1.Anonymous1;
                page.dmOrientation = if job.spec.landscape {
                    DMORIENT_LANDSCAPE
                } else {
                    DMORIENT_PORTRAIT
                } as i16;
                page.dmPaperSize = match job.spec.paper {
                    Paper::Letter => DMPAPER_LETTER,
                    Paper::A4 => DMPAPER_A4,
                    Paper::Legal => DMPAPER_LEGAL,
                    Paper::A3 => DMPAPER_A3,
                } as i16;
                let _ = GlobalUnlock(dialog.0.hDevMode);
            }
        }
        dialog.0.Flags =
            PD_RETURNDC | PD_NOSELECTION | PD_HIDEPRINTTOFILE | PD_USEDEVMODECOPIESANDCOLLATE;
        dialog.0.nMinPage = 1;
        dialog.0.nMaxPage = pages;
        dialog.0.nFromPage = 1;
        dialog.0.nToPage = pages;
        if !PrintDlgW(&mut dialog.0).as_bool() {
            let error = CommDlgExtendedError().0;
            return if error == 0 {
                Ok(false)
            } else {
                Err(format!(
                    "Couldn’t open the system print dialog (error {error})."
                ))
            };
        }
        let (first, end) = if dialog.0.Flags.contains(PD_PAGENUMS) {
            (
                usize::from(dialog.0.nFromPage.clamp(1, pages)) - 1,
                usize::from(dialog.0.nToPage.clamp(1, pages)),
            )
        } else {
            (0, job.pages())
        };
        check_cancel(cancel)?;
        let printer = dialog.0.hDC;
        let title = DOCINFOW {
            cbSize: std::mem::size_of::<DOCINFOW>() as i32,
            lpszDocName: w!("Laika Print"),
            ..Default::default()
        };
        if StartDocW(printer, &title) <= 0 {
            return Err("The printer could not start the job.".into());
        }
        let result = (first..end).try_for_each(|page| print_page(printer, job, page, cancel));
        if let Err(error) = result {
            AbortDoc(printer);
            return Err(error);
        }
        if EndDoc(printer) <= 0 {
            AbortDoc(printer);
            return Err("The printer could not finish the job.".into());
        }
    }
    Ok(true)
}

fn print_page(printer: HDC, job: &Job, page: usize, cancel: &AtomicBool) -> Result<(), String> {
    let raster = job.page(page, DPI, cancel)?;
    let (width, height) = raster.dimensions();
    let rgb = job.colours.screen_rgb(raster);
    let bgra: Vec<u8> = rgb
        .chunks_exact(3)
        .flat_map(|p| [p[2], p[1], p[0], 0])
        .collect();
    let bitmap = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    check_cancel(cancel)?;
    // SAFETY: the printer DC is inside an active document and the top-down bitmap is live
    // through StretchDIBits. An error causes the enclosing job to call AbortDoc.
    unsafe {
        let cap = |index| GetDeviceCaps(Some(printer), index);
        let (paper_w, paper_h) = (
            cap(PHYSICALWIDTH).max(cap(HORZRES)),
            cap(PHYSICALHEIGHT).max(cap(VERTRES)),
        );
        let w = (f64::from(width) * f64::from(cap(LOGPIXELSX)) / f64::from(DPI)).max(1.0);
        let h = (f64::from(height) * f64::from(cap(LOGPIXELSY)) / f64::from(DPI)).max(1.0);
        let scale = (f64::from(paper_w) / w)
            .min(f64::from(paper_h) / h)
            .min(1.0);
        let (w, h) = ((w * scale).round() as i32, (h * scale).round() as i32);
        let (left, top) = (
            (paper_w - w) / 2 - cap(PHYSICALOFFSETX),
            (paper_h - h) / 2 - cap(PHYSICALOFFSETY),
        );
        if StartPage(printer) <= 0 {
            return Err("The printer could not start the page.".into());
        }
        SetStretchBltMode(printer, HALFTONE);
        let sent = StretchDIBits(
            printer,
            left,
            top,
            w,
            h,
            0,
            0,
            width as i32,
            height as i32,
            Some(bgra.as_ptr().cast()),
            &bitmap,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
        if sent == GDI_ERROR as i32 || sent == 0 || EndPage(printer) <= 0 {
            return Err("The printer could not complete the page.".into());
        }
    }
    Ok(())
}
