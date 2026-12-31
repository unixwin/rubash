x=b
outer() {
  local x=$1
  inner() {
    local x=$1
    (
      set -m
      (
        case "$x$1" in
          [ab]*)
            ! false && {
              printf '<%s>\n' "64:$x:$1:$#"
              :
            } || echo "fallback:$?"
          ;;
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
        exit "$?"
      ) &
      wait %1
      echo "wait:$?"
    )
    return 3
  }
  ! inner "$x" next
  echo "fn:$?:$x"
}
outer a b
