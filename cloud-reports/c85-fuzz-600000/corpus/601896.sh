x=ax
i=0
while (( i < 3 )); do
  (( ++i ))
  x+=a
  {
    read -r v
    set -o pipefail
    {
      ! false && {
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            (( n+=1 ))
            printf '%s\0' "90:$?:$x"
            (exit 2)
            return 3
          }
          inner a "$x"
          echo "fn:$?:$x"
        }
        outer ab "$x"
      } || echo "fallback:$?"
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  } 2>&1 >out <<<"in-$x"
  echo "fd:$?"
  cat out
  if (( i > 1 )); then break; fi
done
exit "$?"
