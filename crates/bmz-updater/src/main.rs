use bmz_updater::progress::{ApplyTexts, MessageKind, show_message, use_display_scale};
use std::path::Path;

fn main() {
    use_display_scale();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    // The Linux tar.gz package has its own update protocol and no windows.
    #[cfg(target_os = "linux")]
    match args.as_slice() {
        [option, path] if option == "--apply" => {
            std::process::exit(bmz_updater::linux_tar::apply_command(Path::new(path)))
        }
        [option, root] if option == "--recover" => {
            std::process::exit(bmz_updater::linux_tar::recover_command(Path::new(root)))
        }
        [option] if option == "--help" => {
            println!("bmz-updater --recover PACKAGE_DIR\nInternal: --apply REQUEST.json");
            return;
        }
        _ => {}
    }
    if let [option, path] = args.as_slice()
        && option == "--apply"
    {
        std::process::exit(bmz_updater::process::apply_command(Path::new(path)));
    }
    let result = match args.as_slice() {
        [option, path] if option == "--recover" => bmz_updater::process::recover(Path::new(path)),
        [option, root] if option == "--prepare-installer-dll-cleanup" => {
            bmz_updater::installer::prepare_dll_cleanup(Path::new(root))
        }
        [option, root, version] if option == "--retire-installer-dlls" => {
            bmz_updater::installer::retire_dlls(Path::new(root), &version.to_string_lossy())
        }
        [option, root] if option == "--purge-installer-data" => {
            bmz_updater::installer::purge_installer_data(Path::new(root))
        }
        [option, roaming, local] if option == "--purge-legacy-appdata" => {
            bmz_updater::installer::purge_legacy_appdata(Path::new(roaming), Path::new(local))
        }
        [option] if option == "--help" => {
            println!("bmz-updater --recover INSTALL_DIR\nInternal: --apply REQUEST.json");
            return;
        }
        _ => Err(anyhow::anyhow!("usage: bmz-updater --recover INSTALL_DIR")),
    };
    if let Err(error) = result {
        if args.first().is_some_and(|arg| {
            arg == "--prepare-installer-dll-cleanup"
                || arg == "--retire-installer-dlls"
                || arg == "--purge-installer-data"
                || arg == "--purge-legacy-appdata"
        }) {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        show_message(
            &ApplyTexts::default().title,
            &format!("BMZ update failed.\n{error:#}"),
            MessageKind::Error,
        );
        std::process::exit(1);
    }
}
