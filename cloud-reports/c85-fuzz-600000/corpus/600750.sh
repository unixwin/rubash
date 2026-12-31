x=ax
outer() {
  local x=$1
  inner() {
    local x=$1
    v=$(
      set -T
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      case "$x$1" in
        a*)
          (( n+=1 ))
          printf '%s\0' "41:$x"
          false
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      trap - RETURN
    )
    echo "sub:$?:$v"
    return 3
  }
  inner "$x" next || echo "caught:$?"
  echo "fn:$?:$x"
}
outer a b
exit "$?"
