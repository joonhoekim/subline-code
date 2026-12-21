{ slt, slc }:
let
  terminal = builtins.getFlake ("git+file://" + slt);
  pkgs = terminal.inputs.nixpkgs.legacyPackages.${builtins.currentSystem};
  client = terminal.packages.${builtins.currentSystem}.subline-terminal;
  workbench = builtins.path { path = /. + slc; name = "slc"; };
in
pkgs.runCommand "slc-dev" { nativeBuildInputs = [ pkgs.patchelf ]; } ''
  mkdir -p "$out/bin"
  install -m755 ${workbench} "$out/bin/slc"
  patchelf --set-interpreter "$(patchelf --print-interpreter ${client}/bin/subline-terminald)" \
    --set-rpath "$(patchelf --print-rpath ${client}/bin/subline-terminald)" "$out/bin/slc"
  ln -s ${client}/bin/subline-terminald "$out/bin/subline-terminald"
  cat > "$out/bin/slt-dev" <<EOF
  #!${pkgs.runtimeShell}
  export SLC_BIN="$out/bin/slc"
  # Keep the system daemon when switching between system and development windows.
  if [[ -z \''${SUBLINE_TERMINALD:-} && -x /run/current-system/sw/bin/subline-terminald ]]; then
      export SUBLINE_TERMINALD=/run/current-system/sw/bin/subline-terminald
  fi
  exec ${client}/bin/subline-terminal "\$@"
  EOF
  chmod +x "$out/bin/slt-dev"
  "$out/bin/slc" --help >/dev/null
  "$out/bin/slt-dev" --version
''
