x=a
set -T
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
for i in 1 2 3; do
  if [[ $x = b* ]]; then continue; fi
  (
    (
      outer() {
        local x=$1
        inner() {
          local v=$x
          case "$x$1" in
            a|b?)
              {
                read -r v
                x+=z
                printf '%s\n' "33:$?:$x"
                :
              } &>out <<<"in-$x"
              echo "fd:$?"
              while IFS= read -r v; do echo "file:$v"; done <out
            ;;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
          return 3
        }
        inner a "$x" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer ab "$x"
      exit 3
    ) &
    wait
    echo "wait:$?"
  )
  :
done
trap - DEBUG
exit "$?"
