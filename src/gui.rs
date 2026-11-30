//! Native Win32 GUI (standard Windows controls via `winsafe`, Common Controls v6 from the
//! embedded manifest). Same library calls and the same safety gate as the CLI: Start only
//! enables when the disk passes `guard::assess`, you are admin and the typed serial matches;
//! the worker thread re-checks with `guard::check_destructive` before touching the disk.
use crate::disk::{self, DiskInfo, human};
use crate::ops::{self, WipeOpts};
use crate::{guard, report, sanitize, volumes, win, wipe};
use std::cell::RefCell;
use std::sync::atomic::Ordering;
use winsafe::{self as w, co, gui, prelude::*};

const PATTERNS: [(&str, wipe::Pattern); 3] = [
    ("Zeros (0x00)", wipe::Pattern::Zero),
    ("Ones (0xFF)", wipe::Pattern::Ones),
    ("Random", wipe::Pattern::Random),
];
const METHODS: [(&str, sanitize::Method); 3] = [
    ("Default (let the drive decide)", sanitize::Method::Default),
    ("Crypto erase (NVMe)", sanitize::Method::Crypto),
    ("Block erase (NVMe)", sanitize::Method::Block),
];
const QUICK_MIB: u64 = 10;

/// A UI update sent from the worker thread to run on the UI thread.
type UiTask = Box<dyn FnOnce(&Ui) -> w::AnyResult<()> + Send>;

#[derive(Default)]
struct State {
    admin: bool,
    windows_disk: Option<u32>,
    disks: Vec<DiskInfo>,
    sel: Option<usize>,
    busy: bool,
}

thread_local! {
    // Only touched on the UI thread (event handlers and run_ui_thread closures).
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

#[derive(Clone)]
struct Ui {
    wnd: gui::WindowMain,
    admin_lbl: gui::Label,
    btn_admin: gui::Button,
    btn_refresh: gui::Button,
    disks: gui::ListView,
    details: gui::ListView,
    btn_smart: gui::Button,
    mode: gui::RadioGroup,
    combo: gui::ComboBox,
    chk_quick: gui::CheckBox,
    chk_verify: gui::CheckBox,
    chk_esp: gui::CheckBox,
    serial: gui::Edit,
    btn_start: gui::Button,
    btn_cancel: gui::Button,
    progress: gui::ProgressBar,
    status: gui::Label,
    log: gui::Edit,
}

pub fn run() -> w::AnyResult<i32> {
    let ui = Ui::new();
    ui.events();
    ui.wnd.run_main(None)
}

impl Ui {
    fn new() -> Self {
        let wnd = gui::WindowMain::new(gui::WindowMainOpts {
            title: concat!("diskwipe ", env!("DISKWIPE_VERSION")),
            size: gui::dpi(820, 720),
            style: co::WS::CAPTION
                | co::WS::SYSMENU
                | co::WS::CLIPCHILDREN
                | co::WS::BORDER
                | co::WS::VISIBLE
                | co::WS::MINIMIZEBOX
                | co::WS::MAXIMIZEBOX
                | co::WS::SIZEBOX,
            ..Default::default()
        });
        let (rh, rv) = (gui::Horz::Resize, gui::Vert::None);
        let label = |text: &str, x: i32, y: i32, wd: i32, rb: (gui::Horz, gui::Vert)| {
            gui::Label::new(
                &wnd,
                gui::LabelOpts {
                    text,
                    position: gui::dpi(x, y),
                    size: gui::dpi(wd, 18),
                    resize_behavior: rb,
                    ..Default::default()
                },
            )
        };
        let button = |text: &str, x: i32, y: i32, wd: i32, rb: (gui::Horz, gui::Vert)| {
            gui::Button::new(
                &wnd,
                gui::ButtonOpts {
                    text,
                    position: gui::dpi(x, y),
                    width: gui::dpi_x(wd),
                    height: gui::dpi_y(26),
                    resize_behavior: rb,
                    ..Default::default()
                },
            )
        };
        let check = |text: &str, x: i32, y: i32, wd: i32| {
            gui::CheckBox::new(
                &wnd,
                gui::CheckBoxOpts {
                    text,
                    position: gui::dpi(x, y),
                    size: gui::dpi(wd, 20),
                    resize_behavior: (gui::Horz::None, gui::Vert::Repos),
                    ..Default::default()
                },
            )
        };

        // --- top row
        let admin_lbl = label("", 12, 16, 360, (gui::Horz::None, gui::Vert::None));
        let btn_admin = button(
            "Restart as administrator",
            380,
            12,
            170,
            (gui::Horz::None, gui::Vert::None),
        );
        let btn_refresh = button("Refresh", 718, 12, 90, (gui::Horz::Repos, gui::Vert::None));

        // --- disks
        let disks = gui::ListView::new(
            &wnd,
            gui::ListViewOpts {
                position: gui::dpi(12, 46),
                size: gui::dpi(796, 120),
                control_style: co::LVS::REPORT
                    | co::LVS::NOSORTHEADER
                    | co::LVS::SHOWSELALWAYS
                    | co::LVS::SINGLESEL,
                control_ex_style: co::LVS_EX::FULLROWSELECT | co::LVS_EX::DOUBLEBUFFER,
                columns: &[
                    ("#", gui::dpi_x(36)),
                    ("Model", gui::dpi_x(260)),
                    ("Bus", gui::dpi_x(70)),
                    ("Size", gui::dpi_x(90)),
                    ("Serial", gui::dpi_x(200)),
                    ("Notes", gui::dpi_x(110)),
                ],
                resize_behavior: (rh, rv),
                ..Default::default()
            },
        );

        // --- details
        let details = gui::ListView::new(
            &wnd,
            gui::ListViewOpts {
                position: gui::dpi(12, 174),
                size: gui::dpi(796, 230),
                control_style: co::LVS::REPORT | co::LVS::NOSORTHEADER | co::LVS::NOCOLUMNHEADER,
                control_ex_style: co::LVS_EX::FULLROWSELECT
                    | co::LVS_EX::DOUBLEBUFFER
                    | co::LVS_EX::GRIDLINES,
                columns: &[("Property", gui::dpi_x(170)), ("Value", gui::dpi_x(600))],
                resize_behavior: (gui::Horz::Resize, gui::Vert::Resize),
                ..Default::default()
            },
        );
        let btn_smart = button(
            "Read SMART / health",
            12,
            410,
            160,
            (gui::Horz::None, gui::Vert::Repos),
        );

        // --- operation
        let rep = (gui::Horz::None, gui::Vert::Repos);
        let mode = gui::RadioGroup::new(
            &wnd,
            &[
                gui::RadioButtonOpts {
                    text: "Overwrite (like HDD LLF Tool)",
                    position: gui::dpi(12, 448),
                    size: gui::dpi(220, 20),
                    selected: true,
                    resize_behavior: rep,
                    ..Default::default()
                },
                gui::RadioButtonOpts {
                    text: "Firmware sanitize (SSD)",
                    position: gui::dpi(240, 448),
                    size: gui::dpi(200, 20),
                    resize_behavior: rep,
                    ..Default::default()
                },
            ],
        );
        let combo = gui::ComboBox::new(
            &wnd,
            gui::ComboBoxOpts {
                position: gui::dpi(12, 474),
                width: gui::dpi_x(260),
                items: &PATTERNS.map(|p| p.0),
                selected_item: Some(0),
                resize_behavior: rep,
                ..Default::default()
            },
        );
        let chk_quick = check(
            &format!("Quick: only first and last {QUICK_MIB} MiB"),
            290,
            476,
            260,
        );
        let chk_verify = check("Verify (read back)", 560, 476, 160);
        let chk_esp = check(
            "Disk has an EFI / active partition but is a data disk",
            12,
            504,
            400,
        );
        let _ = label("Type the disk serial to confirm:", 12, 534, 200, rep);
        let serial = gui::Edit::new(
            &wnd,
            gui::EditOpts {
                position: gui::dpi(214, 530),
                width: gui::dpi_x(260),
                height: gui::dpi_y(23),
                resize_behavior: rep,
                ..Default::default()
            },
        );
        let btn_start = button("Start", 490, 528, 100, rep);
        let btn_cancel = button("Cancel", 598, 528, 100, rep);

        // --- progress + status + log
        let progress = gui::ProgressBar::new(
            &wnd,
            gui::ProgressBarOpts {
                position: gui::dpi(12, 564),
                size: gui::dpi(796, 18),
                range: (0, 1000),
                resize_behavior: (gui::Horz::Resize, gui::Vert::Repos),
                ..Default::default()
            },
        );
        let status = label("", 12, 588, 796, (gui::Horz::Resize, gui::Vert::Repos));
        let log = gui::Edit::new(
            &wnd,
            gui::EditOpts {
                position: gui::dpi(12, 610),
                width: gui::dpi_x(796),
                height: gui::dpi_y(98),
                control_style: co::ES::MULTILINE | co::ES::AUTOVSCROLL | co::ES::READONLY,
                window_style: co::WS::CHILD | co::WS::VISIBLE | co::WS::VSCROLL | co::WS::TABSTOP,
                resize_behavior: (gui::Horz::Resize, gui::Vert::Repos),
                ..Default::default()
            },
        );

        Ui {
            wnd,
            admin_lbl,
            btn_admin,
            btn_refresh,
            disks,
            details,
            btn_smart,
            mode,
            combo,
            chk_quick,
            chk_verify,
            chk_esp,
            serial,
            btn_start,
            btn_cancel,
            progress,
            status,
            log,
        }
    }

    fn events(&self) {
        let ui = self.clone();
        self.wnd.on().wm_create(move |_| {
            let admin = guard::is_admin();
            with(|s| s.admin = admin);
            ui.admin_lbl.hwnd().SetWindowText(if admin {
                "Running as administrator"
            } else {
                "Not administrator: you can inspect disks, but not wipe them"
            })?;
            ui.btn_admin
                .hwnd()
                .ShowWindow(if admin { co::SW::HIDE } else { co::SW::SHOW });
            ui.btn_cancel.hwnd().EnableWindow(false);
            ui.refresh()?;
            Ok(0)
        });

        let ui = self.clone();
        self.wnd.on().wm_close(move || {
            if with(|s| s.busy) {
                ui.wnd.hwnd().MessageBox(
                    "A job is running. Cancel it first (wipe) or wait for it to finish (sanitize).",
                    "diskwipe",
                    co::MB::ICONINFORMATION,
                )?;
                return Ok(());
            }
            ui.wnd.hwnd().DestroyWindow()?;
            Ok(())
        });

        let ui = self.clone();
        self.btn_refresh.on().bn_clicked(move || ui.refresh());

        let ui = self.clone();
        self.btn_admin.on().bn_clicked(move || {
            if relaunch_elevated() {
                ui.wnd.close();
            }
            Ok(())
        });

        let ui = self.clone();
        self.disks.on().lvn_item_changed(move |p| {
            if p.uNewState.has(co::LVIS::SELECTED) && !p.uOldState.has(co::LVIS::SELECTED) {
                with(|s| s.sel = Some(p.iItem as usize));
                ui.serial.set_text("")?;
                ui.show_details(false)?;
            }
            Ok(())
        });

        let ui = self.clone();
        self.btn_smart
            .on()
            .bn_clicked(move || ui.show_details(true));

        let ui = self.clone();
        self.mode.on().bn_clicked(move || {
            ui.combo.items().delete_all();
            if ui.is_wipe() {
                ui.combo.items().add(&PATTERNS.map(|p| p.0))?;
            } else {
                ui.combo.items().add(&METHODS.map(|m| m.0))?;
            }
            ui.combo.items().select(Some(0));
            ui.update_controls()
        });

        let ui = self.clone();
        self.combo.on().cbn_sel_change(move || ui.update_controls());
        for c in [&self.chk_quick, &self.chk_verify, &self.chk_esp] {
            let ui = self.clone();
            c.on().bn_clicked(move || ui.update_controls());
        }
        let ui = self.clone();
        self.serial.on().en_change(move || ui.update_controls());

        let ui = self.clone();
        self.btn_start.on().bn_clicked(move || ui.start());

        self.btn_cancel.on().bn_clicked(|| {
            wipe::CANCEL.store(true, Ordering::SeqCst);
            Ok(())
        });
    }

    fn is_wipe(&self) -> bool {
        self.mode.selected_index() != Some(1)
    }

    fn selected(&self) -> Option<DiskInfo> {
        with(|s| s.sel.and_then(|i| s.disks.get(i).cloned()))
    }

    fn overrides(&self) -> guard::Overrides {
        guard::Overrides {
            allow_esp: self.chk_esp.is_checked(),
        }
    }

    fn method(&self) -> sanitize::Method {
        METHODS[self.combo.items().selected_index().unwrap_or(0) as usize % 3].1
    }

    fn refresh(&self) -> w::AnyResult<()> {
        let keep = self.selected().map(|d| d.number);
        let windows_disk = volumes::windows_disk();
        let mut disks = vec![];
        let mut errors = vec![];
        for r in disk::list() {
            match r {
                Ok(d) => disks.push(d),
                Err(e) => errors.push(format!("{e:#}")),
            }
        }
        self.disks.items().delete_all()?;
        for d in &disks {
            let mut notes = vec![];
            if windows_disk == Some(d.number) {
                notes.push("Windows");
            }
            if d.removable {
                notes.push("removable");
            }
            self.disks.items().add(
                &[
                    d.number.to_string(),
                    d.display_name(),
                    d.bus.to_string(),
                    human(d.size_bytes),
                    d.serial.clone(),
                    notes.join(", "),
                ],
                None,
                (),
            )?;
        }
        let sel = keep.and_then(|n| disks.iter().position(|d| d.number == n));
        with(|s| {
            s.windows_disk = windows_disk;
            s.disks = disks;
            s.sel = None;
        });
        self.set_status(&if errors.is_empty() {
            format!("{} disk(s) found", with(|s| s.disks.len()))
        } else {
            format!(
                "{} disk(s) found; errors: {}",
                with(|s| s.disks.len()),
                errors.join("; ")
            )
        })?;
        match sel {
            Some(i) => {
                self.disks.items().get(i as u32).select(true)?;
            }
            None => {
                self.details.items().delete_all()?;
                self.update_controls()?;
            }
        }
        Ok(())
    }

    /// Fills the details list: "Label : value" lines become two columns.
    fn show_details(&self, with_smart: bool) -> w::AnyResult<()> {
        let items = self.details.items();
        items.delete_all()?;
        let Some(d) = self.selected() else {
            return self.update_controls();
        };
        let add = |k: &str, v: &str| items.add(&[k, v], None, ()).map(|_| ());
        // Safety findings first, so they are visible without scrolling.
        let f = guard::assess(&d, &self.overrides());
        for r in &f.refusals {
            add("REFUSED", r)?;
        }
        for wn in &f.warnings {
            add("Warning", wn)?;
        }
        if !f.refusals.is_empty() || !f.warnings.is_empty() {
            add("", "")?;
        }
        let mut text = report::details(&d);
        for l in report::caps(&d) {
            text += &format!("\n  Erase caps   : {l}");
        }
        if with_smart {
            text += "\n\n";
            text +=
                &report::smart_text(&d).unwrap_or_else(|e| format!("SMART : unavailable ({e:#})"));
        }
        for line in text.lines() {
            match line.split_once(" : ") {
                Some((k, v)) => add(k.trim(), v.trim())?,
                None if line.trim().is_empty() => add("", "")?,
                None => add(line.trim(), "")?,
            }
        }
        self.update_controls()
    }

    /// Enables Start only when every rule passes; shows why not in the status line.
    fn update_controls(&self) -> w::AnyResult<()> {
        let busy = with(|s| s.busy);
        let wipe_mode = self.is_wipe();
        for h in [
            self.btn_refresh.hwnd(),
            self.disks.hwnd(),
            self.btn_smart.hwnd(),
            self.combo.hwnd(),
            self.chk_verify.hwnd(),
            self.chk_esp.hwnd(),
            self.serial.hwnd(),
        ] {
            h.EnableWindow(!busy);
        }
        for r in self.mode.iter() {
            r.hwnd().EnableWindow(!busy);
        }
        self.chk_quick.hwnd().EnableWindow(!busy && wipe_mode);
        self.chk_verify.hwnd().EnableWindow(!busy && wipe_mode);
        self.btn_cancel.hwnd().EnableWindow(busy && wipe_mode);

        let blockers = self.blockers();
        self.btn_start
            .hwnd()
            .EnableWindow(!busy && blockers.is_empty());
        self.btn_start.hwnd().SetWindowText(if wipe_mode {
            "Start wipe"
        } else {
            "Start sanitize"
        })?;
        if !busy {
            self.set_status(&if blockers.is_empty() {
                "Ready. Start will ask for confirmation.".to_string()
            } else {
                format!("Start is disabled: {}", blockers.join("; "))
            })?;
        }
        Ok(())
    }

    fn blockers(&self) -> Vec<String> {
        let Some(d) = self.selected() else {
            return vec!["select a disk".into()];
        };
        let mut b = vec![];
        if !guard::assess(&d, &self.overrides()).refusals.is_empty() {
            b.push("this disk is refused (see REFUSED rows)".into());
        }
        if !self.is_wipe() {
            b.extend(sanitize::capabilities(&d, self.method()).blockers);
        }
        if !with(|s| s.admin) {
            b.push("needs administrator rights".into());
        }
        if !guard::serial_matches(&d, &self.serial.text().unwrap_or_default()) {
            b.push("type the disk's serial number".into());
        }
        b
    }

    fn set_status(&self, s: &str) -> w::AnyResult<()> {
        self.status.hwnd().SetWindowText(s)?;
        Ok(())
    }

    fn start(&self) -> w::AnyResult<()> {
        let Some(d) = self.selected() else {
            return Ok(());
        };
        let wipe_mode = self.is_wipe();
        let what = if wipe_mode {
            "overwrite"
        } else {
            "firmware-erase"
        };
        let answer = self.wnd.hwnd().MessageBox(
            &format!(
                "Are you absolutely sure you want to {what} disk {} ({}, {}, serial {})?\n\n\
                 ALL DATA ON THIS DISK WILL BE IRREVERSIBLY DESTROYED.",
                d.number,
                d.display_name(),
                human(d.size_bytes),
                d.serial
            ),
            "Confirm destroy all data",
            co::MB::YESNO | co::MB::ICONWARNING | co::MB::DEFBUTTON2,
        )?;
        if answer != co::DLGID::YES {
            return Ok(());
        }

        let ov = self.overrides();
        let typed = self.serial.text()?;
        let opts = WipeOpts {
            pattern: PATTERNS[self.combo.items().selected_index().unwrap_or(0) as usize % 3].1,
            quick: self.chk_quick.is_checked().then_some(QUICK_MIB),
            verify: self.chk_verify.is_checked(),
        };
        let method = self.method();
        with(|s| s.busy = true);
        wipe::CANCEL.store(false, Ordering::SeqCst);
        self.log.set_text("")?;
        self.progress.set_position(0);
        self.update_controls()?;
        self.set_status("Working... do not unplug or power off the disk.")?;

        let ui = self.clone();
        std::thread::spawn(move || {
            let post = |f: UiTask| {
                let ui2 = ui.clone();
                ui.wnd.run_ui_thread(move || f(&ui2));
            };
            let log = |s: String| {
                post(Box::new(move |u: &Ui| u.append_log(&s)));
            };
            let result = (|| -> anyhow::Result<()> {
                guard::check_destructive(&d, &ov, &typed)?;
                let mut log = log;
                if wipe_mode {
                    let plan = ops::plan_wipe(d.size_bytes, d.sector_size, &opts);
                    log(ops::plan_text(&plan, d.sector_size));
                    let mut last = std::time::Instant::now() - std::time::Duration::from_secs(1);
                    let mut tick = |done: u64, total: u64, mbps: f64, _off: u64| {
                        if last.elapsed().as_millis() < 250 && done < total {
                            return;
                        }
                        last = std::time::Instant::now();
                        let pos = if total == 0 {
                            1000
                        } else {
                            (done as f64 * 1000.0 / total as f64) as u32
                        };
                        let text = format!(
                            "{:.1}%  {} of {}  {:.0} MB/s",
                            pos as f64 / 10.0,
                            human(done),
                            human(total),
                            mbps
                        );
                        post(Box::new(move |u: &Ui| {
                            u.progress.set_position(pos);
                            u.set_status(&text)
                        }));
                    };
                    let rep = ops::wipe_disk(&d, &plan, &mut log, &mut tick)?;
                    let (lines, verdict) = ops::summarize(&rep, plan.total());
                    lines.into_iter().for_each(&mut log);
                    verdict?;
                    log("Initialise the disk and create new partitions (Disk Management).".into());
                } else {
                    post(Box::new(|u: &Ui| {
                        u.progress.set_marquee(true);
                        Ok(())
                    }));
                    let sample = ops::sanitize_disk(&d, method, 3600, &mut log)?;
                    log(format!("Read-back sample: {sample}"));
                }
                Ok(())
            })();
            post(Box::new(move |u: &Ui| {
                u.finish(d.number, result.map_err(|e| format!("{e:#}")))
            }));
        });
        Ok(())
    }

    fn append_log(&self, s: &str) -> w::AnyResult<()> {
        let mut t = self.log.text()?;
        for line in s.lines() {
            if !t.is_empty() {
                t.push_str("\r\n");
            }
            t.push_str(line);
        }
        self.log.set_text(&t)?;
        // scroll to the end
        let len = t.encode_utf16().count() as i32;
        self.log.set_selection(len, len);
        Ok(())
    }

    fn finish(&self, disk: u32, r: Result<(), String>) -> w::AnyResult<()> {
        with(|s| s.busy = false);
        self.progress.set_marquee(false);
        let ok = r.is_ok();
        if ok {
            self.progress.set_position(1000);
        }
        let msg = match &r {
            Ok(()) => format!("Disk {disk}: finished."),
            Err(e) => format!("Disk {disk}: {e}"),
        };
        self.append_log(&msg)?;
        self.refresh()?;
        self.set_status(&msg)?;
        self.wnd.hwnd().MessageBox(
            &msg,
            "diskwipe",
            if ok {
                co::MB::ICONINFORMATION
            } else {
                co::MB::ICONERROR
            },
        )?;
        Ok(())
    }
}

fn relaunch_elevated() -> bool {
    let exe = std::env::current_exe().unwrap_or_default();
    let (op, file, params) = (
        win::wide("runas"),
        win::wide(&exe.to_string_lossy()),
        win::wide("gui"),
    );
    let r = unsafe {
        win::ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            params.as_ptr(),
            std::ptr::null(),
            1,
        )
    };
    r > 32
}
