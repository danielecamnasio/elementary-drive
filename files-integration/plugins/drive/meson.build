drive_plugin_dir = join_paths(plugin_dir, 'core')

shared_module(
    'files-drive',
    'plugin.vala',
    dependencies : [pantheon_files_core_dep],
    install: true,
    install_dir: drive_plugin_dir,
)

install_data(
    'drive.plug',
    install_dir: drive_plugin_dir
)
