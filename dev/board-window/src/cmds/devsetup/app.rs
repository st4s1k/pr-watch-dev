use super::Setup;
use crate::cmds::devhome::DevHome;
use crate::Error;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder};
use num_traits::ToPrimitive;
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{Options, Tree};
use std::collections::btree_map::Entry;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const APP_NAME: &str = "PR Watch Devboard";
pub const BUNDLE_ID: &str = "dev.prwatch.devboard";
pub const EXECUTABLE: &str = "prw-dev";
pub const BOARD_EXECUTABLE: &str = "prw-dev-board";

const ICON_SVG: &str = include_str!("../../../assets/icons/icon-dev.svg");
const ICNS_CHUNKS: [([u8; 4], u32); 10] = [
    (*b"icp4", 16),
    (*b"icp5", 32),
    (*b"ic11", 32),
    (*b"ic12", 64),
    (*b"ic07", 128),
    (*b"ic13", 256),
    (*b"ic08", 256),
    (*b"ic14", 512),
    (*b"ic09", 512),
    (*b"ic10", 1024),
];

pub const BUNDLE_ARGS: &str = "--out <dir> [--bins <dir>] [--version <version>]";
pub const BUNDLE_HELP: &str =
    "builds PR Watch Devboard.app in <dir> with release binaries, AppIcon.icns and Info.plist.";

pub struct AppBundle;

impl AppBundle {
    pub fn in_app_bundle(exe: &Path) -> bool {
        let Some(macos) = exe.parent() else {
            return false;
        };
        if macos.file_name().and_then(|n| n.to_str()) != Some("MacOS") {
            return false;
        }
        let Some(contents) = macos.parent() else {
            return false;
        };
        if contents.file_name().and_then(|n| n.to_str()) != Some("Contents") {
            return false;
        }
        let Some(app) = contents.parent() else {
            return false;
        };
        app.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
    }

    pub fn should_launch_board(exe: &Path, args: &[String]) -> bool {
        Self::in_app_bundle(exe) && args.iter().all(|arg| arg.starts_with("-psn_"))
    }

    fn escaped(text: &str) -> String {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }

    pub fn normalized_version(version: &str) -> String {
        let trimmed = version.trim().trim_start_matches('v');
        if trimmed.is_empty() {
            "0.0.0".to_string()
        } else {
            trimmed.to_string()
        }
    }

    pub fn info_plist(version: &str) -> String {
        let ver = Self::escaped(&Self::normalized_version(version));
        let name = Self::escaped(APP_NAME);
        let id = Self::escaped(BUNDLE_ID);
        let exec = Self::escaped(EXECUTABLE);
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
  <key>CFBundleName</key><string>{name}</string>\n\
  <key>CFBundleDisplayName</key><string>{name}</string>\n\
  <key>CFBundleIdentifier</key><string>{id}</string>\n\
  <key>CFBundleExecutable</key><string>{exec}</string>\n\
  <key>CFBundleIconFile</key><string>AppIcon</string>\n\
  <key>CFBundlePackageType</key><string>APPL</string>\n\
  <key>CFBundleShortVersionString</key><string>{ver}</string>\n\
  <key>CFBundleVersion</key><string>{ver}</string>\n\
  <key>LSMinimumSystemVersion</key><string>13.0</string>\n\
  <key>LSUIElement</key><false/>\n\
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>\n\
  <key>NSHighResolutionCapable</key><true/>\n\
</dict>\n\
</plist>\n"
        )
    }

    fn render_png(svg: &str, size: u32) -> Result<Vec<u8>, Error> {
        let tree = Tree::from_str(svg, &Options::default())
            .map_err(|why| Error::Failed(format!("could not parse icon SVG: {why}")))?;
        let mut pixmap = Pixmap::new(size, size)
            .ok_or_else(|| Error::Failed(format!("invalid icon size {size}")))?;
        let tree_size = tree.size();
        let side = size.to_f32().unwrap_or_default();
        let transform = Transform::from_scale(side / tree_size.width(), side / tree_size.height());
        resvg::render(&tree, transform, &mut pixmap.as_mut());
        let mut rgba = Vec::with_capacity(pixmap.data().len());
        for pixel in pixmap.pixels() {
            if pixel.alpha() == 0 {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                let c = pixel.demultiply();
                rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
            }
        }
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(&rgba, size, size, ExtendedColorType::Rgba8)
            .map_err(|why| Error::Failed(format!("could not encode icon PNG: {why}")))?;
        Ok(out)
    }

    pub fn encode_icns() -> Result<Vec<u8>, Error> {
        let mut rendered: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
        for (_, size) in ICNS_CHUNKS {
            if let Entry::Vacant(slot) = rendered.entry(size) {
                slot.insert(Self::render_png(ICON_SVG, size)?);
            }
        }
        let body_len: usize = ICNS_CHUNKS
            .iter()
            .map(|(_, size)| 8 + rendered[size].len())
            .sum();
        let total_len = 8 + body_len;
        let mut out = Vec::with_capacity(total_len);
        out.extend_from_slice(b"icns");
        out.extend_from_slice(&u32::try_from(total_len).unwrap_or(u32::MAX).to_be_bytes());
        for (tag, size) in ICNS_CHUNKS {
            let png = &rendered[&size];
            out.extend_from_slice(&tag);
            let chunk_len = u32::try_from(8 + png.len()).unwrap_or(u32::MAX);
            out.extend_from_slice(&chunk_len.to_be_bytes());
            out.extend_from_slice(png);
        }
        Ok(out)
    }

    pub fn app_path(out_dir: &Path) -> PathBuf {
        out_dir.join(format!("{APP_NAME}.app"))
    }

    fn copy_executable(src: &Path, dst: &Path) -> Result<(), Error> {
        fs::copy(src, dst)?;
        fs::set_permissions(dst, fs::Permissions::from_mode(0o755))?;
        Ok(())
    }

    pub fn create_in(bins_dir: &Path, out_dir: &Path, version: &str) -> Result<PathBuf, Error> {
        let cli = bins_dir.join(EXECUTABLE);
        if !cli.is_file() {
            return Err(Error::Failed(format!(
                "missing release binary {}",
                cli.display()
            )));
        }
        fs::create_dir_all(out_dir)?;
        let pid = std::process::id();
        let stage = out_dir.join(format!(".{APP_NAME}.new.{pid}.app"));
        let old = out_dir.join(format!(".{APP_NAME}.old.{pid}.app"));
        let final_app = Self::app_path(out_dir);
        for dir in [&stage, &old] {
            if let Err(err) = fs::remove_dir_all(dir) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("devsetup: could not remove {}: {err}", dir.display());
                }
            }
        }
        let outcome = (|| -> Result<(), Error> {
            let macos = stage.join("Contents/MacOS");
            let resources = stage.join("Contents/Resources");
            fs::create_dir_all(&macos)?;
            fs::create_dir_all(&resources)?;
            Self::copy_executable(&cli, &macos.join(EXECUTABLE))?;
            let board = bins_dir.join(BOARD_EXECUTABLE);
            if board.is_file() {
                Self::copy_executable(&board, &macos.join(BOARD_EXECUTABLE))?;
            }
            fs::write(stage.join("Contents/Info.plist"), Self::info_plist(version))?;
            fs::write(resources.join("AppIcon.icns"), Self::encode_icns()?)?;
            Ok(())
        })();
        if let Err(why) = outcome {
            if let Err(err) = fs::remove_dir_all(&stage) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("devsetup: could not remove {}: {err}", stage.display());
                }
            }
            return Err(why);
        }
        if final_app.exists() {
            fs::rename(&final_app, &old)?;
        }
        if let Err(why) = fs::rename(&stage, &final_app) {
            if old.exists() {
                if let Err(err) = fs::rename(&old, &final_app) {
                    eprintln!("devsetup: could not restore {}: {err}", final_app.display());
                }
            }
            if let Err(err) = fs::remove_dir_all(&stage) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("devsetup: could not remove {}: {err}", stage.display());
                }
            }
            return Err(why.into());
        }
        if let Err(err) = fs::remove_dir_all(&old) {
            if err.kind() != std::io::ErrorKind::NotFound {
                eprintln!("devsetup: could not remove {}: {err}", old.display());
            }
        }
        Ok(final_app)
    }

    fn sign_adhoc(app: &Path) -> Result<(), Error> {
        if !cfg!(target_os = "macos")
            || std::env::var_os("PRW_SKIP_CODESIGN").is_some_and(|v| v == "1")
        {
            return Ok(());
        }
        let out = Command::new("/usr/bin/codesign")
            .args(["--force", "--deep", "--sign", "-"])
            .arg(app)
            .output()?;
        if out.status.success() {
            return Ok(());
        }
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(Error::Failed(if err.is_empty() {
            format!("codesign failed for {}", app.display())
        } else {
            err
        }))
    }

    pub fn app_dir() -> PathBuf {
        std::env::var_os("PRW_DEV_APP_DIR")
            .filter(|v| !v.is_empty())
            .map_or_else(|| PathBuf::from("/Applications"), PathBuf::from)
    }

    pub fn install_from(tools: &Path, apps_dir: &Path, version: &str) -> Result<PathBuf, Error> {
        let bins = tools.join("board-window/target/release");
        let app = Self::create_in(&bins, apps_dir, version)?;
        Self::sign_adhoc(&app)?;
        DevHome::mac().save_tools(tools)?;
        Ok(app)
    }

    pub fn refresh_installed(tools: &Path) -> Result<Option<PathBuf>, Error> {
        let explicit_dir = std::env::var_os("PRW_DEV_APP_DIR").filter(|v| !v.is_empty());
        if !cfg!(target_os = "macos") && explicit_dir.is_none() {
            return Ok(None);
        }
        let bins = tools.join("board-window/target/release");
        if !bins.join(EXECUTABLE).is_file() || !bins.join(BOARD_EXECUTABLE).is_file() {
            return Ok(None);
        }
        let dir = explicit_dir.map_or_else(|| PathBuf::from("/Applications"), PathBuf::from);
        Self::install_from(tools, &dir, "0.0.0").map(Some)
    }

    pub fn ensure(s: &mut Setup) {
        println!("App bundle");
        let bins = s.t.join("board-window/target/release");
        if !bins.join(EXECUTABLE).is_file() || !bins.join(BOARD_EXECUTABLE).is_file() {
            let manifest = s.t.join("board-window/Cargo.toml");
            s.build_release("app", "app", EXECUTABLE, &manifest);
        }
        if !bins.join(EXECUTABLE).is_file() {
            return;
        }
        match Self::install_from(&s.t, &Self::app_dir(), "0.0.0") {
            Ok(app) => s.say(format!("installed {}", app.display())),
            Err(why) => s.say_needed(format!("app bundle not installed: {why}")),
        }
    }

    pub fn main_bundle(args: &[String]) -> i32 {
        let mut out_dir: Option<PathBuf> = None;
        let mut bins_dir: Option<PathBuf> = None;
        let mut version = "0.0.0".to_string();
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--out" if i + 1 < args.len() => {
                    out_dir = Some(PathBuf::from(&args[i + 1]));
                    i += 2;
                }
                "--bins" if i + 1 < args.len() => {
                    bins_dir = Some(PathBuf::from(&args[i + 1]));
                    i += 2;
                }
                "--version" if i + 1 < args.len() => {
                    version.clone_from(&args[i + 1]);
                    i += 2;
                }
                _ => {
                    eprintln!("usage: prw-dev run app-bundle {BUNDLE_ARGS}");
                    return 2;
                }
            }
        }
        let Some(out_dir) = out_dir else {
            eprintln!("usage: prw-dev run app-bundle {BUNDLE_ARGS}");
            return 2;
        };
        let bins_dir = bins_dir
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|exe| exe.parent().map(Path::to_path_buf))
            })
            .unwrap_or_default();
        match Self::create_in(&bins_dir, &out_dir, &version) {
            Ok(app) => {
                println!("{}", app.display());
                0
            }
            Err(why) => {
                eprintln!("app-bundle: {why}");
                1
            }
        }
    }
}
