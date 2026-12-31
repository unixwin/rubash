x=ab
trap 'echo "EXIT:$?:$x"' EXIT
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      read -r v
      case "$x" in
        a*)
          printf '%s\n' "30:$x:$1:$#" >&2
          (exit 6)
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    } &>out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    return "$?"
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer bx
