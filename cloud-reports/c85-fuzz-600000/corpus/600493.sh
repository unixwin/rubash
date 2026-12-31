x=b
trap 'echo "EXIT:$?:$x" >&2' EXIT
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      for ((i=1;i<=3;i++)); do
        if (( i > 1 )); then break; fi
        printf '%s\0' "27:$x:$1:$#" >&2
        (exit 3)
        :
      done
    } >out 2>&1
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    return 3
  }
  ! inner a "$x"
  echo "fn:$?:$x"
}
outer "$x" b
echo "end:$?:$x"
