x=by
{
  read -r v
  (
    (
      case "$x$i" in
        [ab]*)
          (( n+=1 ))
          printf '%s\n' "9:$?:$x"
          :
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    ) &
    wait
    echo "wait:$?"
  )
} >>out 2>&1 <<<"in-$x"
echo "fd:$?"
cat out
exit "$?"
