x=b
set -E
trap 'echo "ERR:$?:$x" >&2' ERR
[[ -n $x ]] && {
  {
    (
      (
        case "$x$1" in
          [ab]*)
            outer() {
              local x=$1
              inner() {
                local v=$x
                printf '<%s>\n' "92:$x"
                false
                return "$?"
              }
              inner "$x" next && echo "yes:$x"
              echo "fn:$?:$x"
            }
            outer ab "$x"
          ;;
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
        exit 3
      ) &
      wait
      echo "wait:$?"
    )
  } >>out 2>&1
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} || echo "fallback:$?"
trap - ERR
