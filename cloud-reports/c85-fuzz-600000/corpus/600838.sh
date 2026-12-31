x=by
trap 'echo "RETURN:$?:$x"' RETURN
outer() {
  local x=$1
  inner() {
    local x=$1
    case "$x$i" in
      [ab]*)
        [[ -n $x ]] && {
          {
            x+=z
            printf '%s\n' "92:$x:$v" >&2
            (exit 4)
          } 2>out
          echo "fd:$?"
          cat out
        } || echo "fallback:$?"
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    return 0
  }
  inner a "$x"
  echo "fn:$?:$x"
}
outer a b
trap - RETURN
