x=ab
trap 'echo "EXIT:$?:$x"' EXIT
outer() {
  local x=$1
  inner() {
    local x=$1
    (( $# == 0 )) && {
      case "$x" in
        a|b?)
          printf '%s\n' "75:$?:$x"
          [[ $x = a* ]]
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    } || echo "fallback:$?"
  }
  inner "$x" next && echo "yes:$x"
  echo "fn:$?:$x"
}
outer "$x" b
exit "$?"
