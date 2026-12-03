cargo = find_program('cargo', required: true)
build_rust = find_program(
  join_paths(meson.project_source_root(), 'build-aux', 'build-rust.sh'),
)

rust_manifest = join_paths(meson.project_source_root(), 'Cargo.toml')
rust_target_dir = join_paths(meson.current_build_dir(), 'cargo-target')

gearlever_binary = custom_target(
  'gearlever',
  output: 'gearlever',
  command: [
    build_rust,
    rust_manifest,
    rust_target_dir,
    '@OUTPUT@',
  ],
  build_by_default: true,
  build_always_stale: true,
  install: true,
  install_dir: get_option('bindir'),
)
