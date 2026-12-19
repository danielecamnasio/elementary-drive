elementary_drive_plugin_dir = join_paths(plugin_dir, 'core')

shared_module(
    'files-elementary-drive',
    'plugin.vala',
    dependencies : [pantheon_files_core_dep],
    install: true,
    install_dir: elementary_drive_plugin_dir,
)

install_data(
    'elementary-drive.plug',
    install_dir: elementary_drive_plugin_dir
)
