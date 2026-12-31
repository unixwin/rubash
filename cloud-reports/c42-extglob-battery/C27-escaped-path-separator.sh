shopt -s extglob
v=lib/sub/src/main
printf '<%s>\n' "${v//@(lib\/sub|src)/P}"
