x=by
if (( $# == 0 )); then
  trap 'echo "ERR:$?:$x"' ERR
  set -o pipefail
  {
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        (
          set -m
          (
            case "$x" in
              a|b?)
                (( n+=1 ))
                printf '<%s>\n' "27:$x:$1:$#"
                echo "err:$x" >&2
              ;;&
              b*|*a) echo "also:$?:$x" ;;&
              *) echo "other:$x" ;;
            esac
          ) &
          wait -f %+
          echo "wait:$?"
        )
        return "$?"
      }
      inner b || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  trap - ERR
else
  echo "no:$x"
fi
exit "$?"
