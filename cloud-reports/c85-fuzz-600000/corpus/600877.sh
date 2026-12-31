x=a
(
  set -m
  (
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        ! false && {
          {
            read -r v
            case "$x$1" in
              [ab]*)
                printf '<%s>\n' "80:$x" >&2
                (( n % 2 ))
              ;;
              b*|*a) echo "also:$?:$x" ;;&
              *) echo "other:$x" ;;
            esac
          } &>out <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        } || echo "fallback:$?"
        return 3
      }
      ! inner b
      echo "fn:$?:$x"
    }
    outer bx
  ) &
  wait %1
  echo "wait:$?"
)
