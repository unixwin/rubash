x=ab
{
  (
    set -m
    (
      case "$x" in
        a*|b*)
          (( n+=1 ))
          printf '%s ' "14:$x"
          :
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      exit "$?"
    ) &
    wait %1
    echo "wait:$?"
  )
} >>out 2>&1
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
