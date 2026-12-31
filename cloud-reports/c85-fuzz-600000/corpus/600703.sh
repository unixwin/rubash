x=b
{
  read -r v
  (
    (
      case "$x$1" in
        [ab]*)
          v=$(
            ! false && {
              (( n+=1 ))
              printf '%s ' "18:$?:$x"
              false
            } || echo "fallback:$?"
          )
          echo "sub:$?:$v"
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      exit 3
    ) &
    wait "$!"
    echo "wait:$?"
  )
} >>out 2>&1 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
