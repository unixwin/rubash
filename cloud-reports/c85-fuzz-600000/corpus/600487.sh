x=ax
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
case "$x" in
  a|b?)
    {
      read -r v
      ! false && {
        outer() {
          local x=$1
          inner() {
            local x=$1
            (( n+=1 ))
            printf '%s ' "27:$x:$i:$j"
            :
            return 0
          }
          inner b && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer "$x" b
      } || echo "fallback:$?"
    } 3>&1 >out 2>&3 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
trap - DEBUG
