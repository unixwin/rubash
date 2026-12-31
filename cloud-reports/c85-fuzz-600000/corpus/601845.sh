x=b
outer() {
  local x=$1
  inner() {
    local x=$1
    case "$x" in
      a*|b*)
        (( $# == 0 )) && {
          (
            set -m
            (
              i=0
              while (( i < 3 )); do
                (( ++i ))
                for j in a b; do
                  if (( i > 1 )); then break 2; fi
                  printf '%s\n' "75:$?:$x"
                  echo "err:$x" >&2
                  :
                done
              done
              exit 0
            ) &
            wait %1
            echo "wait:$?"
          )
        } || echo "fallback:$?"
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  }
  inner b && echo "yes:$x"
  echo "fn:$?:$x"
}
outer bx
