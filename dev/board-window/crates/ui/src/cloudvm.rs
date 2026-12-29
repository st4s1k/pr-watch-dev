use crate::controls::{self, Controls, Kind};
use crate::gcp::config::{
    GcpVmConfig, COMMON_ZONES, DEFAULT_DISK_GB, DEFAULT_IDLE_MINUTES, DEFAULT_INSTANCE_NAME,
    DEFAULT_MACHINE_TYPE, DEFAULT_MONTHLY_CAP_USD, DEFAULT_ZONE,
};
use crate::gcp::state::{GcpVmSnap, VmStatus};
use crate::parts::pill;
use crate::run::cmd;
use crate::Board;
use eframe::egui::{self, Label, RichText, Ui};
use prw_ui::icons::Icon;
use prw_ui::theme::{self, Tone, BODY, CONTROL_HIGH, SMALL};

#[derive(Default)]
pub struct CloudVmForm {
    pub key_input: String,
    pub key_override: Option<bool>,
    pub confirm_delete: bool,
    synced: Option<GcpVmConfig>,
    pub project: String,
    pub zone: String,
    pub instance_name: String,
    pub machine_type: String,
    pub disk_gb: String,
    pub idle_minutes: String,
    pub monthly_cap_usd: String,
}

impl CloudVmForm {
    fn sync_from(&mut self, cfg: &GcpVmConfig) {
        if self.synced.as_ref() == Some(cfg) {
            return;
        }
        let clean = cfg.normalized();
        self.project = clean.project;
        self.zone = clean.zone;
        self.instance_name = clean.instance_name;
        self.machine_type = clean.machine_type;
        self.disk_gb = clean.disk_gb.to_string();
        self.idle_minutes = clean.idle_minutes.to_string();
        self.monthly_cap_usd = format_cap(clean.monthly_cap_usd);
        self.synced = Some(cfg.clone());
    }
}

fn format_cap(val: f64) -> String {
    if (val - val.round()).abs() < 0.005 {
        format!("{:.0}", val.round())
    } else {
        format!("{val:.2}")
    }
}

fn status_tone(status: VmStatus) -> Tone {
    match status {
        VmStatus::Running => Tone::Green,
        VmStatus::Starting | VmStatus::Stopping | VmStatus::Preempted => Tone::Amber,
        VmStatus::Stopped | VmStatus::NotCreated | VmStatus::Unknown => Tone::Plain,
    }
}

fn idle_text(snap: &GcpVmSnap, now_secs: i64) -> String {
    if snap.state.status != VmStatus::Running {
        return "Idle: —".to_string();
    }
    let Some(last) = snap.state.last_active_ts.or(snap.state.started_at_ts) else {
        return "Idle: —".to_string();
    };
    let mins = now_secs.saturating_sub(last) / 60;
    if mins <= 0 {
        "Active now".to_string()
    } else {
        format!("Idle {mins} min")
    }
}

pub fn body(ui: &mut Ui, b: &mut Board) {
    let gcp = (*b.snap.gcp_vm).clone();
    b.cloud_vm.sync_from(&gcp.config);
    let t = theme::tokens(ui.ctx());
    let cap = gcp.config.normalized().monthly_cap_usd;
    let has_key = b.cloud_vm.key_override.unwrap_or(gcp.has_key);

    ui.spacing_mut().item_spacing.y = theme::SMALL_GAP;

    status_section(ui, &gcp, cap);
    ui.add_space(theme::ROW_GAP);
    key_section(ui, b, &gcp, has_key);
    ui.add_space(theme::ROW_GAP);
    config_section(ui, b, &gcp);
    ui.add_space(theme::ROW_GAP);
    actions_section(ui, b);
    ui.add_space(theme::ROW_GAP);

    ui.add(
        Label::new(
            RichText::new(
                "Set a GCP Billing budget alert in Google Cloud Console. Only st4s1k/pr-watch commits touch this VM.",
            )
            .font(theme::regular(SMALL))
            .color(t.muted),
        )
        .wrap(),
    );
}

fn status_section(ui: &mut Ui, gcp: &GcpVmSnap, cap: f64) {
    let t = theme::tokens(ui.ctx());
    ui.label(
        RichText::new("VM status")
            .font(theme::semibold(BODY))
            .color(t.text),
    );
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = theme::ROW_GAP;
        pill(
            ui,
            gcp.state.status.label(),
            status_tone(gcp.state.status),
            matches!(gcp.state.status, VmStatus::Starting | VmStatus::Stopping),
        );
        let ip = gcp.state.external_ip.as_deref().unwrap_or("No IP");
        ui.label(RichText::new(format!("IP: {ip}")).color(t.muted));
        let now = jiff::Timestamp::now().as_second();
        ui.label(RichText::new(idle_text(gcp, now)).color(t.muted));
        ui.label(
            RichText::new(format!(
                "Spend: ${:.2} / ${cap:.2}",
                gcp.state.estimated_usd
            ))
            .color(t.text),
        );
        if gcp.budget_reached() {
            pill(ui, "Cap reached", Tone::Amber, false);
        }
    });
    if let Some(err) = gcp.state.last_error.as_deref().filter(|s| !s.is_empty()) {
        ui.add(Label::new(RichText::new(err).color(t.red)).wrap());
    }
}

fn key_section(ui: &mut Ui, b: &mut Board, gcp: &GcpVmSnap, has_key: bool) {
    let t = theme::tokens(ui.ctx());
    ui.label(
        RichText::new("Service account key")
            .font(theme::semibold(BODY))
            .color(t.text),
    );
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = theme::ROW_GAP;
        Controls::flip(ui, b, "Enable GCP VM", gcp.config.enabled, |on| {
            cmd(&["gcp", "set", "enabled", if on { "true" } else { "false" }])
        });
        ui.label(RichText::new("Enable GCP VM").color(t.text));
        if has_key {
            pill(ui, "Key saved", Tone::Green, false);
        } else {
            pill(ui, "No key", Tone::Amber, false);
        }
    });

    let key_label = ui.label(
        RichText::new("Service account JSON")
            .font(theme::regular(SMALL))
            .color(t.muted),
    );
    let field_w = ui.available_width().min(theme::SIDE_LEFT);
    let saving = b.in_flight("Save key");
    let clearing = b.in_flight("Clear key");
    ui.add_enabled(
        !saving,
        prw_ui::controls::field(&mut b.cloud_vm.key_input)
            .password(true)
            .hint_text("Paste GCP service account JSON")
            .desired_width(field_w),
    )
    .labelled_by(key_label.id);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = theme::ROW_GAP;
        let can_save = !saving && !b.cloud_vm.key_input.trim().is_empty();
        let save_res = ui.add_enabled_ui(can_save, |ui| {
            Controls::plain_button(
                ui,
                Icon::Check,
                if saving { "Saving key..." } else { "Save key" },
                Kind::Plain,
            )
        });
        if save_res.inner.clicked() {
            let raw = std::mem::take(&mut b.cloud_vm.key_input);
            b.save_gcp_key(raw);
        }

        let clear_res = ui.add_enabled_ui(has_key && !clearing, |ui| {
            Controls::plain_button(
                ui,
                Icon::CleanUp,
                if clearing { "Clearing..." } else { "Clear key" },
                Kind::Plain,
            )
        });
        if clear_res.inner.clicked() {
            b.clear_gcp_key();
        }
    });
}

fn config_section(ui: &mut Ui, b: &mut Board, gcp: &GcpVmSnap) {
    let t = theme::tokens(ui.ctx());
    ui.label(
        RichText::new("VM configuration")
            .font(theme::semibold(BODY))
            .color(t.text),
    );
    let field_w = ui.available_width().min(theme::SIDE_LEFT);

    if text_row(
        ui,
        "GCP Project ID",
        "my-gcp-project",
        &mut b.cloud_vm.project,
        field_w,
    ) {
        let val = b.cloud_vm.project.trim().to_string();
        b.press("GCP Project ID", cmd(&["gcp", "set", "project", &val]));
    }

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = theme::ROW_GAP;
        ui.label(RichText::new("Zone").color(t.muted));
        let mut zones: Vec<String> = COMMON_ZONES.iter().map(|z| (*z).to_string()).collect();
        let shown = if b.cloud_vm.zone.trim().is_empty() {
            DEFAULT_ZONE.to_string()
        } else {
            b.cloud_vm.zone.clone()
        };
        if !zones.contains(&shown) {
            zones.push(shown.clone());
        }
        if let Some(picked) = Controls::dropdown(ui, "Zone", &shown, &zones, &[]) {
            b.cloud_vm.zone.clone_from(&picked);
            b.press("Zone", cmd(&["gcp", "set", "zone", &picked]));
        }
    });

    if text_row(
        ui,
        "Instance name",
        DEFAULT_INSTANCE_NAME,
        &mut b.cloud_vm.instance_name,
        field_w,
    ) {
        let val = b.cloud_vm.instance_name.trim().to_string();
        b.press("Instance name", cmd(&["gcp", "set", "instance_name", &val]));
    }

    if text_row(
        ui,
        "Machine type",
        DEFAULT_MACHINE_TYPE,
        &mut b.cloud_vm.machine_type,
        field_w,
    ) {
        let val = b.cloud_vm.machine_type.trim().to_string();
        b.press("Machine type", cmd(&["gcp", "set", "machine_type", &val]));
    }

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = theme::ROW_GAP;
        Controls::flip(ui, b, "Spot VM", gcp.config.spot, |on| {
            cmd(&["gcp", "set", "spot", if on { "true" } else { "false" }])
        });
        ui.label(RichText::new("Spot VM").color(t.text));
    });

    if text_row(
        ui,
        "Disk size GB",
        &DEFAULT_DISK_GB.to_string(),
        &mut b.cloud_vm.disk_gb,
        theme::TICKET_TITLE_MIN.min(field_w),
    ) {
        let val = b.cloud_vm.disk_gb.trim().to_string();
        b.press("Disk size GB", cmd(&["gcp", "set", "disk_gb", &val]));
    }

    if text_row(
        ui,
        "Idle stop minutes",
        &DEFAULT_IDLE_MINUTES.to_string(),
        &mut b.cloud_vm.idle_minutes,
        theme::TICKET_TITLE_MIN.min(field_w),
    ) {
        let val = b.cloud_vm.idle_minutes.trim().to_string();
        b.press(
            "Idle stop minutes",
            cmd(&["gcp", "set", "idle_minutes", &val]),
        );
    }

    if text_row(
        ui,
        "Monthly cap USD",
        &format!("${}", format_cap(DEFAULT_MONTHLY_CAP_USD)),
        &mut b.cloud_vm.monthly_cap_usd,
        theme::TICKET_TITLE_MIN.min(field_w),
    ) {
        let val = b.cloud_vm.monthly_cap_usd.trim().to_string();
        b.press(
            "Monthly cap USD",
            cmd(&["gcp", "set", "monthly_cap_usd", &val]),
        );
    }
}

fn text_row(ui: &mut Ui, name: &str, hint: &str, value: &mut String, width: f32) -> bool {
    let t = theme::tokens(ui.ctx());
    let mut commit = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = theme::ROW_GAP;
        let label = ui.label(RichText::new(name).color(t.muted));
        let res = ui
            .add_sized(
                egui::vec2(width, CONTROL_HIGH),
                prw_ui::controls::field(value)
                    .hint_text(hint)
                    .desired_width(width),
            )
            .labelled_by(label.id);
        if res.lost_focus() {
            commit = true;
        }
    });
    commit
}

fn actions_section(ui: &mut Ui, b: &mut Board) {
    let t = theme::tokens(ui.ctx());
    ui.label(
        RichText::new("VM actions")
            .font(theme::semibold(BODY))
            .color(t.text),
    );
    let narrow = ui.available_width() < theme::SIDE_RIGHT;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = theme::ROW_GAP;
        action_button(
            ui,
            b,
            Icon::Plus,
            "Test & create",
            "Creating...",
            cmd(&["gcp", "create"]),
        );
        action_button(
            ui,
            b,
            Icon::Play,
            "Start",
            "Starting...",
            cmd(&["gcp", "start"]),
        );
        action_button(
            ui,
            b,
            Icon::Stop,
            "Stop",
            "Stopping...",
            cmd(&["gcp", "stop"]),
        );
        if !narrow {
            delete_controls(ui, b);
        }
    });
    if narrow {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = theme::ROW_GAP;
            delete_controls(ui, b);
        });
    }

    let active: Vec<&str> = [
        ("Test & create", "Creating VM..."),
        ("Start", "Starting VM..."),
        ("Stop", "Stopping VM..."),
        ("Delete VM", "Deleting VM..."),
    ]
    .into_iter()
    .filter(|(what, _)| b.in_flight(what))
    .map(|(_, note)| note)
    .collect();
    if !active.is_empty() {
        ui.horizontal_wrapped(|ui| {
            controls::dot(ui, t.amber, true);
            ui.label(RichText::new(active.join(" · ")).color(t.muted));
        });
    }
}

fn action_button(
    ui: &mut Ui,
    b: &mut Board,
    icon: Icon,
    words: &str,
    pending_words: &str,
    command: crate::run::Cmd,
) {
    let pending = b.in_flight(words);
    let shown = if pending { pending_words } else { words };
    let res = ui.add_enabled_ui(!pending, |ui| {
        Controls::plain_button(ui, icon, shown, Kind::Plain)
    });
    if res.inner.clicked() {
        b.press(words, command);
    }
}

fn delete_controls(ui: &mut Ui, b: &mut Board) {
    let deleting = b.in_flight("Delete VM");
    if b.cloud_vm.confirm_delete {
        if ui
            .add_enabled_ui(!deleting, |ui| {
                prw_ui::controls::danger_button(
                    ui,
                    Some(Icon::Warning.image(theme::ICON_BOX)),
                    "Confirm delete",
                )
            })
            .inner
            .clicked()
        {
            b.cloud_vm.confirm_delete = false;
            b.press("Delete VM", cmd(&["gcp", "delete"]));
        }
        if Controls::plain_button(ui, Icon::Close, "Cancel", Kind::Plain).clicked() {
            b.cloud_vm.confirm_delete = false;
        }
    } else {
        let label = if deleting { "Deleting..." } else { "Delete VM" };
        let res = ui.add_enabled_ui(!deleting, |ui| {
            prw_ui::controls::danger_button(ui, Some(Icon::Warning.image(theme::ICON_BOX)), label)
        });
        if res.inner.clicked() {
            b.cloud_vm.confirm_delete = true;
        }
    }
}
