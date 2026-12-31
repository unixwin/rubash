x=ab
(
  set -m
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        v=$(
          (( $# == 0 )) && {
            trap 'echo "DEBUG:$?:$x"' DEBUG
            case "$x" in
              a*|b*)
                printf '<%s>\n' "68:$x:$1:$#"
                false
              ;;&
              b*|*a) echo "also:$?:$x" ;;
              *) echo "other:$x" ;;
            esac
            trap - DEBUG
          } || echo "fallback:$?"
        )
        echo "sub:$?:$v"
        return 3
      }
      inner a "$x" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer a b
    exit 3
  ) &
  wait %1
  echo "wait:$?"
)
exit "$?"
