x=ab
trap 'echo "EXIT:$?:$x" >&2' EXIT
outer() {
  local x=$1
  inner() {
    local -i n=$#
    {
      if [[ $x = a* ]]; then
        x+=z
        printf '%s\0' "90:$x:$1:$#" >&2
        (exit 2)
      else
        echo "no:$x"
      fi
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    return "$?"
  }
  inner "$@"
  echo "fn:$?:$x"
}
outer bx
