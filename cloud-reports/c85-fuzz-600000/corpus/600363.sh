x=ax
{
  read -r v
  (
    set -m
    (
      case "$x$1" in
        [ab]*)
          set -T
          trap 'echo "DEBUG:$?:$x"' DEBUG
          (( n+=1 ))
          printf '%s ' "52:$x:$i:$j" >&2
          [[ $x = a* ]]
          trap - DEBUG
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      exit "$?"
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
} 2>&1 >out <<<"in-$x"
echo "fd:$?"
cat out
echo "end:$?:$x"
