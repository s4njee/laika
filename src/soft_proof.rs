//! Soft proofing (L24): Develop's loupe shows the photo as an output profile would print it.
//!
//! - **S** (or the toolbar's Soft proofing button) turns it on. The photo then goes through
//!   the chosen profile and back to the screen ([`crate::imaging::proof`]), its surround
//!   takes the paper's white, and the histogram and the values under the pointer are those
//!   of the proof.
//! - The Soft proofing panel, under the histogram, chooses the **profile** (every output
//!   profile in the Mac's ColorSync folders, or a file through "Other…"), the **intent**
//!   (perceptual or relative), and whether to **simulate paper and ink**.
//! - **⇧S**, or the panel's checkbox, marks in red the pixels the destination cannot print.
//! - **Create proof copy** makes a virtual copy tagged with the profile, intent and
//!   simulation and named after the profile. A proof copy is always proofed against its own
//!   tag, so two prints of one photo keep their own settings; other photos use whatever was
//!   chosen last.
//!
//! The proof starts from the pipeline's colours, those outside sRGB included: the proof's
//! table is read in the pipeline's last step ([`Target::proofed`]), from values that
//! nothing has rounded yet, and takes them through the destination and on to the display's
//! own profile (L29). The gamut warning is a second develop that asks the same table what
//! the destination can't hold.

use crate::shortcuts::Command;
use crate::develop_help::{ControlHelp, ACTIVATE, CHOOSE};
use std::path::Path;
use std::sync::Arc;

use gpui_pre::{Context, Div, Entity, Hsla, PathPromptOptions, Subscription, div, prelude::*, px};
use mkit::button::{Button, Size as ButtonSize, Variant as ButtonVariant};
use mkit::checkbox::{self, Checkbox};
use mkit::segmented_control::{self, Item as Segment, SegmentedControl};
use mkit::select::{self, OptionItem, Select};
use serde_json::{Value, json};

use crate::app::{Module, Laika};
use crate::catalog::{ProofSetup, Source};
use crate::develop::labelled_row;
use crate::host;
use crate::imaging::proof::{self, Intent, ProfileInfo, Proof, Space};
#[cfg(test)]
use crate::imaging::proof::WARNING;
use crate::imaging::space::Target;
use crate::imaging::{ClipOverlay, Developed, mark_clipping};
use crate::ui::{self, MONO, palette, section_title, theme};

/// The Select's entry that opens a file dialog rather than naming a profile.
const OTHER: &str = "other…";

/// A proof ready to put a developed image through: the table, and whether to mark what the
/// destination can't hold.
#[derive(Clone)]
pub struct Pass {
    pub proof: Arc<Proof>,
    pub gamut_warning: Option<[u8; 3]>,
}

impl PartialEq for Pass {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.proof, &other.proof) && self.gamut_warning == other.gamut_warning
    }
}

impl Pass {
    /// The colour space a photo is developed into for this pass: the display's, by way of the
    /// proof. The proof's table is read in the pipeline's last step, from its own values.
    pub fn space(&self) -> Target {
        Target::proofed(self.proof.clone())
    }

    /// The space the same photo is developed into to find what the destination can't hold:
    /// white where it can't.
    pub fn gamut(&self) -> Target {
        Target::gamut_of(self.proof.clone())
    }

    /// Finish a photo developed into [`Self::space`]. Its histogram is the proof's already
    /// (as Lightroom's is). Clipping is marked on the proof, so a simulated paper white
    /// never reads as clipped; pixels the destination can't hold are marked last using
    /// `map`: the same photo developed into [`Self::gamut`], which is only
    /// asked for when the warning is on.
    /// Returns the proof without any marks when some were painted, for reading values from.
    pub fn finish(&self, developed: &mut Developed, clip: ClipOverlay, map: impl FnOnce() -> Developed) -> Option<Vec<u8>> {
        let clean = (clip.any() || self.gamut_warning.is_some()).then(|| developed.bgra.clone());
        mark_clipping(developed, clip.for_display(&self.proof.display_target()));
        if let Some([red, green, blue]) = self.gamut_warning {
            let map = map();
            if map.bgra.len() == developed.bgra.len() {
                let warning = [blue, green, red];
                for (out, outside) in developed.bgra.chunks_exact_mut(4).zip(map.bgra.chunks_exact(4)) {
                    if outside[0] != 0 {
                        out[..3].copy_from_slice(&warning);
                    }
                }
            }
        }
        clean
    }
}

pub struct SoftProof {
    pub on: bool,
    /// Mark the pixels the destination can't reproduce.
    pub warn: bool,
    /// What a photo that isn't a proof copy is proofed against: the setup chosen last.
    pub setup: Option<ProofSetup>,
    /// The output profiles found on this Mac, once they have been looked for.
    pub profiles: Vec<ProfileInfo>,
    looked: bool,
    /// The table for the setup in use, or why there is none.
    built: Option<(ProofSetup, Result<Arc<Proof>, String>)>,
    /// The setup a table is being made for.
    building: Option<ProofSetup>,
    pub profile: Entity<Select>,
    /// The names the Select lists, to tell when it has to be made again.
    listed: Vec<String>,
    profile_subscription: Option<Subscription>,
    pub intent: Entity<SegmentedControl>,
    pub bpc: Entity<Checkbox>,
    pub simulate: Entity<Checkbox>,
    pub warning: Entity<Checkbox>,
}

pub fn new_proof(cx: &mut Context<Laika>) -> (SoftProof, Vec<Subscription>) {
    let intent = cx.new(|_| {
        SegmentedControl::controlled(
            "Rendering intent",
            [Intent::Perceptual, Intent::Relative].iter().map(|i| Segment::new(i.id(), i.label())).collect(),
            Some(Intent::default().id().into()),
        )
    });
    let bpc = cx.new(|_| Checkbox::controlled("Black-point compensation", true));
    let simulate = cx.new(|_| Checkbox::controlled("Simulate paper & ink", false));
    let warning = cx.new(|_| Checkbox::controlled("Show out-of-gamut colours", false));
    let subscriptions = vec![
        cx.subscribe(&intent, |this, _, e: &segmented_control::ValueChanged, cx| {
            if let Some(intent) = e.0.as_deref().and_then(Intent::from_id) {
                this.change_proof_setup(cx, |setup| setup.intent = intent);
            }
        }),
        cx.subscribe(&bpc, |this, _, event: &checkbox::ChangeRequested, cx| {
            this.change_proof_setup(cx, |setup| setup.black_point_compensation = event.0);
        }),
        cx.subscribe(&simulate, |this, _, e: &checkbox::ChangeRequested, cx| {
            let simulate = e.0;
            this.change_proof_setup(cx, |setup| setup.simulate = simulate);
        }),
        cx.subscribe(&warning, |this, _, e: &checkbox::ChangeRequested, cx| {
            if this.proof.warn != e.0 {
                this.toggle_gamut_warning(cx);
            }
        }),
    ];
    let profile = cx.new(|_| Select::controlled("Proof profile", Vec::new(), None));
    let proof = SoftProof {
        on: false,
        warn: false,
        setup: None,
        profiles: Vec::new(),
        looked: false,
        built: None,
        building: None,
        profile,
        listed: Vec::new(),
        profile_subscription: None,
        intent,
        bpc,
        simulate,
        warning,
    };
    (proof, subscriptions)
}

impl SoftProof {
    pub fn to_json(&self) -> Value {
        json!({ "on": self.on, "warn": self.warn, "setup": self.setup.as_ref().map(ProofSetup::to_json) })
    }

    /// What a catalog stored; anything missing is the default.
    pub fn restore(&mut self, stored: Option<&Value>) {
        let get = |key: &str| stored.and_then(|s| s.get(key));
        self.on = get("on").and_then(Value::as_bool).unwrap_or(false);
        self.warn = get("warn").and_then(Value::as_bool).unwrap_or(false);
        self.setup = get("setup").and_then(ProofSetup::from_json);
    }
}

/// The profile to start with when none has been chosen: sRGB if this Mac lists it (the proof
/// of an sRGB photo against sRGB changes nothing, which is the honest place to begin).
fn first_choice(profiles: &[ProfileInfo]) -> Option<&ProfileInfo> {
    profiles.iter().find(|p| p.name.starts_with("sRGB")).or_else(|| profiles.first())
}

#[cfg(test)]
fn setup_for(profile: &ProfileInfo, like: Option<&ProofSetup>) -> ProofSetup {
    ProofSetup {
        profile: profile.name.clone(),
        path: profile.path.clone(),
        intent: like.map_or_else(Intent::default, |s| s.intent),
        black_point_compensation: like.is_none_or(|s| s.black_point_compensation),
        simulate: like.is_some_and(|s| s.simulate),
    }
}

fn space_name(space: Space) -> &'static str {
    match space {
        Space::Rgb => "RGB",
        Space::Cmyk => "CMYK",
        Space::Gray => "Grey",
    }
}

impl Laika {
    /// What the active photo is proofed against: its own tag if it is a proof copy, otherwise
    /// the setup chosen last.
    pub fn proof_setup(&self) -> Option<ProofSetup> {
        let own = self.has_photos().then(|| self.photo().proof.clone()).flatten();
        own.or_else(|| self.proof.setup.clone()).or_else(|| {
            use crate::settings::PROOF_DEFAULT_PROFILE;
            let (name, path) = if let Some(path) = self.catalog_setting(&PROOF_DEFAULT_PROFILE) {
                let name = self.proof.profiles.iter().find(|profile| profile.path == path)
                    .map(|profile| profile.name.clone())
                    .or_else(|| path.file_stem().map(|stem| stem.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| "Default proof profile".into());
                (name, path)
            } else {
                let profile = first_choice(&self.proof.profiles)?;
                (profile.name.clone(), profile.path.clone())
            };
            Some(self.default_proof_setup(name, path))
        })
    }

    fn default_proof_setup(&self, profile: String, path: std::path::PathBuf) -> ProofSetup {
        use crate::settings::{PROOF_DEFAULT_BPC, PROOF_DEFAULT_INTENT};
        ProofSetup {
            profile, path,
            intent: self.catalog_setting(&PROOF_DEFAULT_INTENT),
            black_point_compensation: self.catalog_setting(&PROOF_DEFAULT_BPC),
            simulate: false,
        }
    }

    /// The proof to put the loupe's photo through, when soft proofing is on and its table is
    /// ready.
    /// The table was made for another display: make it again.
    pub fn forget_proof_table(&mut self) {
        (self.proof.built, self.proof.building) = (None, None);
    }

    pub fn proof_pass(&self) -> Option<Pass> {
        if !self.proof.on {
            return None;
        }
        let setup = self.proof_setup()?;
        match &self.proof.built {
            Some((built, Ok(proof))) if *built == setup => {
                let gamut_warning = self.proof.warn.then(|| {
                    let rgb = self.prefs.value(&crate::settings::GAMUT_WARNING_COLOR).rgb();
                    proof.display_target().from_srgb_codes(rgb)
                });
                Some(Pass { proof: proof.clone(), gamut_warning })
            }
            _ => None,
        }
    }

    /// S: proof the loupe, or show it plain again. From the Library it goes to Develop first.
    pub fn toggle_soft_proofing(&mut self, cx: &mut Context<Self>) {
        // The profiles to proof through are files, installed or picked: with no files there
        // are none to choose from.
        if !self.has_photos() || !crate::host::FILES {
            return;
        }
        if self.module != Module::Develop {
            self.proof.on = true;
            self.set_module(Module::Develop, cx);
        } else {
            self.proof.on = !self.proof.on;
        }
        self.proof_changed(cx);
    }

    /// ⇧S: mark what the destination can't print. It only means something while proofing.
    pub fn toggle_gamut_warning(&mut self, cx: &mut Context<Self>) {
        if !self.proof.on {
            return;
        }
        self.proof.warn = !self.proof.warn;
        self.proof_changed(cx);
    }

    fn proof_changed(&mut self, cx: &mut Context<Self>) {
        self.sync_proof(cx);
        self.request_develop(cx);
        self.save_ui_state();
        cx.notify();
    }

    /// Change the active photo's proof setup: a proof copy's own tag, and what other photos
    /// will be proofed against from now on.
    pub fn change_proof_setup(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut ProofSetup)) {
        let Some(mut setup) = self.proof_setup() else { return };
        let before = setup.clone();
        change(&mut setup);
        if setup == before {
            return;
        }
        if self.has_photos() && self.photo().proof.is_some() {
            self.photo_mut().proof = Some(setup.clone());
            self.save_now(cx);
        }
        self.proof.setup = Some(setup);
        self.proof_changed(cx);
    }

    /// The Select chose a profile by name, or asked for a file.
    fn proof_profile_chosen(&mut self, name: &str, cx: &mut Context<Self>) {
        if name == OTHER {
            if !host::FILES {
                return;
            }
            let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Choose profile".into()) });
            cx.spawn(async move |this, cx| {
                let Ok(Ok(Some(paths))) = picked.await else { return };
                let Some(file) = paths.into_iter().next() else { return };
                this.update(cx, |this, cx| this.use_proof_profile(&file, cx)).ok();
            })
            .detach();
            return;
        }
        let Some(profile) = self.proof.profiles.iter().find(|p| p.name == name).cloned() else { return };
        self.set_proof_profile(profile, cx);
    }

    /// Proof against the profile in `file`, which need not be in a ColorSync folder.
    pub fn use_proof_profile(&mut self, file: &Path, cx: &mut Context<Self>) {
        match proof::describe(file) {
            Some(profile) => {
                if !self.proof.profiles.iter().any(|p| p.name == profile.name) {
                    self.proof.profiles.push(profile.clone());
                    self.proof.profiles.sort_by_key(|p| p.name.to_lowercase());
                }
                self.set_proof_profile(profile, cx);
            }
            None => {
                let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.show_notice(format!("“{name}” isn't an output profile Laika can proof against"), cx);
            }
        }
    }

    fn set_proof_profile(&mut self, profile: ProfileInfo, cx: &mut Context<Self>) {
        if self.proof_setup().is_none() {
            self.proof.setup = Some(self.default_proof_setup(profile.name, profile.path));
            return self.proof_changed(cx);
        }
        self.change_proof_setup(cx, |setup| {
            setup.profile = profile.name.clone();
            setup.path = profile.path.clone();
        });
    }

    /// Look through the ColorSync folders, in the background, the first time proofing is on.
    fn look_for_profiles(&mut self, cx: &mut Context<Self>) {
        self.proof.looked = true;
        let found = cx.background_executor().spawn(async { proof::installed() });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            this.update(cx, |this, cx| this.profiles_found(found, cx)).ok();
        })
        .detach();
    }

    pub(crate) fn profiles_found(&mut self, mut found: Vec<ProfileInfo>, cx: &mut Context<Self>) {
        // Keep any that were added by file meanwhile.
        for extra in std::mem::take(&mut self.proof.profiles) {
            if !found.iter().any(|p| p.name == extra.name) {
                found.push(extra);
            }
        }
        found.sort_by_key(|p| p.name.to_lowercase());
        self.proof.profiles = found;
        self.proof_changed(cx);
    }

    /// Bring the panel's controls in line, and see that the table for the setup in use exists
    /// or is being made. Called every frame.
    pub fn sync_proof(&mut self, cx: &mut Context<Self>) {
        if !self.proof.on || !self.has_photos() {
            return;
        }
        if !self.proof.looked {
            self.look_for_profiles(cx);
        }
        let setup = self.proof_setup();
        // The profiles found, and the one in use even if it is from somewhere else.
        let mut names: Vec<String> = self.proof.profiles.iter().map(|p| p.name.clone()).collect();
        if let Some(setup) = &setup
            && !names.contains(&setup.profile)
        {
            names.push(setup.profile.clone());
        }
        if names != self.proof.listed {
            let options: Vec<OptionItem> = names
                .iter()
                .map(|name| {
                    let space = self.proof.profiles.iter().find(|p| &p.name == name).map(|p| p.space);
                    // RGB is what most are: say so only for the others.
                    match space {
                        Some(space) if space != Space::Rgb => OptionItem::new(name.clone(), format!("{name} · {}", space_name(space))),
                        _ => OptionItem::new(name.clone(), name.clone()),
                    }
                })
                // A profile from somewhere else is a file to choose.
                .chain(host::FILES.then(|| OptionItem::new(OTHER, "Other…")))
                .collect();
            let chosen = setup.as_ref().map(|s| s.profile.clone());
            self.proof.profile = cx.new(|_| Select::controlled("Proof profile", options, chosen));
            self.proof.profile_subscription = Some(cx.subscribe(&self.proof.profile, |this, _, e: &select::ValueChanged, cx| {
                if let Some(name) = e.0.clone() {
                    this.proof_profile_chosen(&name, cx);
                }
            }));
            self.proof.listed = names;
        }
        let chosen = setup.as_ref().map(|s| s.profile.as_str());
        if self.proof.profile.read(cx).value() != chosen {
            let chosen = chosen.map(str::to_string);
            self.proof.profile.update(cx, |select, cx| select.set_value(chosen, cx));
        }
        let (intent, simulate) = setup.as_ref().map_or((Intent::default(), false), |s| (s.intent, s.simulate));
        if self.proof.intent.read(cx).value() != Some(intent.id()) {
            self.proof.intent.update(cx, |control, cx| control.set_value(Some(intent.id().into()), cx));
        }
        let bpc = setup.as_ref().is_none_or(|setup| setup.black_point_compensation);
        if self.proof.bpc.read(cx).is_checked() != bpc {
            self.proof.bpc.update(cx, |control, cx| control.set_checked(bpc, cx));
        }
        if self.proof.simulate.read(cx).is_checked() != simulate {
            self.proof.simulate.update(cx, |check, cx| check.set_checked(simulate, cx));
        }
        let warn = self.proof.warn;
        if self.proof.warning.read(cx).is_checked() != warn {
            self.proof.warning.update(cx, |check, cx| check.set_checked(warn, cx));
        }
        // The table: made off the main thread, once for each setup.
        let Some(setup) = setup else {
            if self.proof.built.is_some() {
                self.forget_proof_table();
                self.request_develop(cx);
            }
            return;
        };
        let ready = self.proof.built.as_ref().is_some_and(|(built, _)| *built == setup);
        if ready || self.proof.building.as_ref() == Some(&setup) {
            return;
        }
        self.proof.building = Some(setup.clone());
        // The proof ends in the display's own space, as everything the loupe paints does.
        let screen = crate::imaging::space::display();
        let job = cx.background_executor().spawn({
            let setup = setup.clone();
            let screen = screen.clone();
            async move { Proof::load_for(&setup.path, setup.intent, setup.simulate, setup.black_point_compensation, &screen).map(Arc::new) }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                // Only the setup asked for last is of any use.
                if this.proof.building.as_ref() == Some(&setup) && crate::imaging::space::display() == screen {
                    this.proof.building = None;
                    this.proof.built = Some((setup, result));
                    this.request_develop(cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// A virtual copy of the active photo, tagged with the setup it is being proofed against.
    pub fn create_proof_copy(&mut self, cx: &mut Context<Self>) {
        let Some(setup) = self.proof_setup().filter(|_| self.has_photos()) else { return };
        let id = self.selected;
        let profile = setup.profile.clone();
        // Like any virtual copy, it joins the collection it was made in.
        let collection = match &self.source {
            Source::Collection(c) => self.catalog.collections.iter().position(|x| &x.id == c && x.takes_photos()),
            _ => None,
        };
        let before = self.catalog_before();
        let copy = self.catalog.proof_copy(id, setup);
        self.dirty.insert(copy);
        if let Some(at) = collection
            && self.catalog.collections[at].members.contains(&id)
        {
            let collection = self.catalog.collections[at].id.clone();
                self.catalog.add_to_collection(&collection, &[copy]);
            self.catalog_dirty = true;
        }
        self.record_added(before, &[copy], "create proof copy");
        self.gallery = None;
        self.timeline = None;
        self.save_now(cx);
        self.select(copy, cx);
        let name = self.catalog.photo(copy).name.clone();
        self.show_notice(format!("Created a proof copy of {name} for {profile}"), cx);
    }

    /// A proofing-only surround, optionally sampled from the simulated paper.
    pub(crate) fn proof_surround(&self) -> Option<Hsla> {
        if !self.proof.on { return None; }
        let surround = self.prefs.value(&crate::settings::PROOF_SURROUND);
        if surround != crate::appearance::Surround::Paper {
            return Some(surround.color().into());
        }
        let [r, g, b] = self.proof_pass()?.proof.paper();
        Some(gpui_pre::rgb(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)).into())
    }

    /// Over the loupe: that this is a proof and of what, or why it isn't one yet.
    pub(crate) fn render_proof_note(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.proof.on {
            return None;
        }
        let t = theme(cx);
        let setup = self.proof_setup();
        let (text, detail) = match (&setup, &self.proof.built) {
            (None, _) if self.proof.profiles.is_empty() => ("Looking for profiles…".to_string(), None),
            (None, _) => ("No profile chosen".to_string(), None),
            (Some(setup), Some((built, Err(error)))) if built == setup => (format!("No proof: {error}"), None),
            (Some(setup), Some((built, Ok(_)))) if built == setup => ("Proof preview".to_string(), Some(setup.profile.clone())),
            (Some(setup), _) => ("Reading the profile…".to_string(), Some(setup.profile.clone())),
        };
        Some(
            div()
                .debug_selector(|| "proof-note".into())
                .absolute()
                .top(px(t.spacing.medium))
                .left(px(t.spacing.medium))
                .px(px(t.spacing.small))
                .h(px(t.controls.xsmall))
                .flex()
                .items_center()
                .gap(px(t.spacing.small))
                .rounded(px(t.radii.small))
                .bg(ui::rgba(0x0a0a0a, 0.7))
                .text_size(px(t.typography.caption))
                .text_color(ui::PHOTO_TEXT)
                .child(text)
                .children(detail.map(|name| div().font_family(MONO).text_color(ui::PHOTO_TEXT_MUTED).child(name))),
        )
    }

    /// The Soft proofing panel, under the histogram while proofing is on.
    pub(crate) fn render_proof_panel(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.proof.on {
            return None;
        }
        let p = palette(cx);
        let t = theme(cx);
        let setup = self.proof_setup();
        let tagged = self.has_photos() && self.photo().proof.is_some();
        // Nothing is ever outside a grey destination's "gamut": the proof shows the loss.
        let space = setup.as_ref().and_then(|s| self.proof.profiles.iter().find(|p| p.name == s.profile)).map(|p| p.space);
        let hint = match (tagged, space) {
            (true, _) => "This is a proof copy: it keeps this profile and these settings.",
            (false, Some(Space::Gray)) => crate::strings::text(cx, "A grey profile holds no colour, so nothing is marked as out of gamut."),
            (false, _) => "The proof uses the active display profile. Print adjustments belong on a proof copy.",
        };
        Some(
            div()
                .debug_selector(|| "proof-panel".into())
                .flex()
                .flex_col()
                .gap(px(t.spacing.small))
                .p(px(t.spacing.medium))
                .border_b_1()
                .border_color(p.border)
                .child(section_title("Soft proofing", cx).child(crate::develop_help::panel_help("soft-proofing", "Soft proofing", cx)))
                .child(
                    labelled_row("Profile", cx)
                        .child(div().debug_selector(|| "proof-profile".into()).flex_1().min_w(px(0.0)).child(self.proof.profile.clone().help("tip-proof-profile", "Proof profile", crate::strings::text(cx, "Choose the destination color profile to preview."), CHOOSE))),
                )
                .child(
                    labelled_row("Intent", cx)
                        .child(div().debug_selector(|| "proof-intent".into()).flex_1().min_w(px(0.0)).child(self.proof.intent.clone().help("tip-rendering-intent", "Rendering intent", "Choose how colors outside the destination gamut are mapped.", CHOOSE))),
                )
                .child(div().debug_selector(|| "proof-bpc".into()).child(self.proof.bpc.clone()))
                .child(div().debug_selector(|| "proof-simulate".into()).child(self.proof.simulate.clone().help("tip-simulate-paper-ink", "Simulate Paper & Ink", crate::strings::text(cx, "Preview the contrast and color of the destination paper and ink."), ACTIVATE)))
                .child(div().debug_selector(|| "proof-warning".into()).child(self.proof.warning.clone().help("tip-gamut-warning", "Gamut warning", "Mark colors the destination cannot reproduce.", Command::ToggleGamutWarning.label(cx))))
                .child(
                    div().debug_selector(|| "proof-copy".into()).flex().flex_col().child(
                        Button::new("Create proof copy")
                            .id(ui::id("create-proof-copy"))
                            .variant(ButtonVariant::Secondary)
                            .size(ButtonSize::Small)
                            .disabled(setup.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.create_proof_copy(cx)))
                            .help("proof-copy-help", "Create proof copy", "Make a virtual copy for these proof settings.", ACTIVATE),
                    ),
                )
                .child(div().text_size(px(t.typography.caption)).text_color(p.text_muted).child(hint)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imaging::Histogram;

    const PRINTER: &str = "/System/Library/ColorSync/Profiles/Generic CMYK Profile.icc";

    /// Four patches developed for a pass: a saturated blue no press can print, a mid grey, a
    /// clipped white and a black.
    fn patches(pass: &Pass, clip: ClipOverlay) -> (Developed, Option<Vec<u8>>) {
        use crate::imaging::{Prepared, Settings, Show, SourceImage, develop_to};
        let colours: [[u8; 3]; 4] = [[0, 0, 255], [128, 128, 128], [255, 255, 255], [0, 0, 0]];
        let rgb = colours.iter().flatten().copied().collect();
        let source = SourceImage { width: 4, height: 1, rgb, linear: None, as_shot: None, scale: 1.0, shot: None, reference: None };
        let prepared = Prepared::new(Arc::new(source));
        let white = crate::imaging::DEFAULT_WHITE;
        let mut developed = develop_to(&prepared, &Settings::default(), white, Show::Photo, &pass.space());
        let clean = pass.finish(&mut developed, clip, || develop_to(&prepared, &Settings::default(), white, Show::Photo, &pass.gamut()));
        (developed, clean)
    }

    /// The backlog's first check: for a printer profile, the warning paints the pixels that
    /// are out of gamut and no others.
    #[test]
    fn the_gamut_warning_marks_what_a_printer_cannot_print() {
        let Ok(proof) = Proof::load_for(Path::new(PRINTER), Intent::Relative, false, true, &Target::SRGB) else { return };
        let proof = Arc::new(proof);
        let pixel = |d: &Developed, i: usize| [d.bgra[i * 4 + 2], d.bgra[i * 4 + 1], d.bgra[i * 4]];

        let (plain, clean) = patches(&Pass { proof: proof.clone(), gamut_warning: None }, ClipOverlay::default());
        assert_eq!(clean, None);
        assert_ne!(pixel(&plain, 0), [0, 0, 255], "the blue is pulled into what the press can print");
        assert_ne!(pixel(&plain, 0), WARNING);
        assert_eq!(pixel(&plain, 2), [255, 255, 255], "paper white is the display's white unless paper is simulated");
        assert!(pixel(&plain, 1).iter().all(|&c| c.abs_diff(128) <= 3), "grey stays grey: {:?}", pixel(&plain, 1));

        let (warned, clean) = patches(&Pass { proof: proof.clone(), gamut_warning: Some(WARNING) }, ClipOverlay::default());
        let clean = clean.expect("the proof without marks");
        assert_eq!(pixel(&warned, 0), WARNING, "the blue is marked");

        let custom = [14, 224, 77];
        let (recoloured, _) = patches(
            &Pass { proof: proof.clone(), gamut_warning: Some(custom) },
            ClipOverlay::default(),
        );
        assert_eq!(pixel(&recoloured, 0), custom);
        for i in 1..4 {
            assert_eq!(pixel(&warned, i), pixel(&plain, i), "patch {i} is in gamut and shows as proofed");
        }
        assert_eq!(clean, plain.bgra, "values are read from the proof under the marks");
        assert_eq!(warned.bgra[3], 255, "alpha is left alone");
        // The histogram is the proof's, marks or no marks.
        assert_eq!((&warned.histogram.r, &warned.histogram.b), (&plain.histogram.r, &plain.histogram.b));
        assert_eq!(plain.histogram.r.iter().sum::<u32>(), 4, "every pixel is counted");

        // Clipping is judged on the proof: with paper simulated, white is no longer 255.
        let both = ClipOverlay { highlights: true, shadows: true, ..Default::default() };
        let (marked, _) = patches(&Pass { proof: proof.clone(), gamut_warning: None }, both);
        assert_eq!(pixel(&marked, 2), [255, 0, 0], "clipped white, as without a proof");
        let paper = Arc::new(Proof::load_for(Path::new(PRINTER), Intent::Relative, true, true, &Target::SRGB).unwrap());
        let (simulated, _) = patches(&Pass { proof: paper.clone(), gamut_warning: None }, both);
        let (white, black) = (pixel(&simulated, 2), pixel(&simulated, 3));
        let off = white.iter().zip(paper.paper()).map(|(a, b)| a.abs_diff(b)).max().unwrap();
        assert!(off <= 1 && white[2] < 250, "white is the paper: {white:?} against {:?}", paper.paper());
        assert!(black.iter().all(|&c| c > 0), "ink black is not the display's black: {black:?}");

        // Two passes over one table are the same pass, and develop into the same space;
        // another table or setting is not.
        assert!(Pass { proof: proof.clone(), gamut_warning: Some(WARNING) } == Pass { proof: proof.clone(), gamut_warning: Some(WARNING) });
        assert!(Pass { proof: proof.clone(), gamut_warning: Some(WARNING) } != Pass { proof: proof.clone(), gamut_warning: None });
        assert!(Pass { proof: proof.clone(), gamut_warning: Some(WARNING) } != Pass { proof: paper.clone(), gamut_warning: Some(WARNING) });
        let pass = Pass { proof: proof.clone(), gamut_warning: None };
        assert!(pass.space() == pass.space() && pass.space() != Pass { proof: paper, gamut_warning: None }.space());
        assert!(pass.space().through_table() && pass.gamut().through_table() && pass.space() != pass.gamut());
        assert!(!Target::proofing().through_table());
    }

    /// A proof against sRGB is the photo, whatever is done to its colours: the table is read
    /// from the pipeline's own values and sRGB's edges lie on its nodes. (Tables over a
    /// wider space, read from 8-bit pixels or across sRGB's edge, moved saturated colours by
    /// up to 18 levels.)
    #[test]
    fn a_proof_against_srgb_is_the_photo() {
        use crate::imaging::{Param, Prepared, Settings, Show, develop, develop_to, scene};
        let srgb = Path::new("/System/Library/ColorSync/Profiles/sRGB Profile.icc");
        let Ok(proof) = Proof::load_for(srgb, Intent::Relative, false, true, &Target::SRGB) else { return };
        let pass = Pass { proof: Arc::new(proof), gamut_warning: None };
        let prepared = Prepared::new(Arc::new(scene::sample(0).render(600, 400)));
        for settings in [Settings::default(), Settings::default().with(&[(Param::Saturation, 100.0), (Param::Vibrance, 100.0)])] {
            let plain = develop(&prepared, &settings, crate::imaging::DEFAULT_WHITE);
            let proofed = develop_to(&prepared, &settings, crate::imaging::DEFAULT_WHITE, Show::Photo, &pass.space());
            let furthest = plain.bgra.iter().zip(&proofed.bgra).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(furthest <= 1, "moved by {furthest} levels");
            // Nothing sRGB holds is outside sRGB; with the colours pushed, some of it is.
            let map = develop_to(&prepared, &settings, crate::imaging::DEFAULT_WHITE, Show::Photo, &pass.gamut());
            let outside = map.bgra.chunks_exact(4).filter(|px| px[0] != 0).count();
            let clipped = plain.bgra.chunks_exact(4).filter(|px| px[..3].iter().any(|v| *v == 0 || *v == 255)).count();
            assert!(outside <= clipped, "{outside} marked, {clipped} at sRGB's edge");
            assert_eq!(outside > 0, settings != Settings::default(), "{outside} marked");
        }
    }

    #[test]
    fn the_first_profile_offered_is_srgb() {
        let profile = |name: &str, space| ProfileInfo { path: format!("/p/{name}.icc").into(), name: name.into(), space };
        let listed = [profile("Adobe RGB (1998)", Space::Rgb), profile("Generic CMYK Profile", Space::Cmyk), profile("sRGB IEC61966-2.1", Space::Rgb)];
        assert_eq!(first_choice(&listed).map(|p| p.name.as_str()), Some("sRGB IEC61966-2.1"));
        assert_eq!(first_choice(&listed[..2]).map(|p| p.name.as_str()), Some("Adobe RGB (1998)"));
        assert_eq!(first_choice(&[]), None);
        // A new profile keeps the intent and simulation already chosen.
        let like = ProofSetup { profile: "x".into(), path: "/x.icc".into(), intent: Intent::Relative, black_point_compensation: true, simulate: true };
        let next = setup_for(&listed[1], Some(&like));
        assert_eq!((next.profile.as_str(), next.intent, next.simulate), ("Generic CMYK Profile", Intent::Relative, true));
        assert_eq!(next.path, Path::new("/p/Generic CMYK Profile.icc"));
    }
}
