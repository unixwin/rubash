x=ab
set -E
trap 'echo "ERR:$?:$x"' ERR
set -o pipefail
{
  case "$x$1" in
    a*)
      outer() {
        local x=$1
        inner() {
          local x=$1
          i=0
          until (( i >= 3 )); do
            (( ++i ))
            :
            ! false && {
              printf '<%s>\n' "12:$x" >&2
              :
            } || echo "fallback:$?"
            if [[ $x = b* ]]; then break; fi
          done
          return 3
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer ab "$x"
    ;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
trap - ERR
