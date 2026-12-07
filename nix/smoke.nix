# What `nix flake check` runs against the package: the CLI reports the
# version it was built as, the daemon searches the store for its engines,
# every engine starts, and every shared object the binaries, the engines
# and the QML modules load resolves.
{
  runCommand,
  dettivo,
  glibc,
}:

runCommand "dettivo-smoke" { nativeBuildInputs = [ glibc.bin ]; } ''
  version="$(${dettivo}/bin/dettivo --version)"
  echo "$version"
  case "$version" in
    *"${dettivo.version}"*) ;;
    *) echo "smoke: dettivo --version does not name ${dettivo.version}" >&2; exit 1 ;;
  esac
  # The daemon looks for its engines in the store, not under /usr.
  grep -q "${dettivo}/lib/dettivo/engines" ${dettivo}/bin/dettivod
  for engine in ${dettivo}/lib/dettivo/engines/dettivo-engine-*; do
    "$engine" --help >/dev/null
  done
  missing=0
  for object in ${dettivo}/bin/.*-wrapped ${dettivo}/bin/dettivo* ${dettivo}/lib/dettivo/engines/* \
    $(find ${dettivo}/lib/dettivo/qml -name '*.so'); do
    [ -f "$object" ] && head -c 4 "$object" | grep -q ELF || continue
    if ldd "$object" | grep 'not found'; then
      echo "smoke: $object has unresolved libraries" >&2
      missing=1
    fi
  done
  [ "$missing" = 0 ]
  touch "$out"
''
