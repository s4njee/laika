use gpui_pre::Context;

use crate::app::Laika;

impl Laika {
    pub(crate) fn open_external_link(&mut self, url: &str, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.network.work_offline() {
            self.show_settings_notice(
                "Work offline is on. Turn it off in Privacy to open this web link.",
                crate::settings::WORK_OFFLINE.definition,
                cx,
            );
            return;
        }
        cx.open_url(url);
    }
}

pub(crate) fn open_full_disk_access(cx: &mut gpui_pre::App) {
    cx.open_url(
        "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_AllFiles",
    );
}
