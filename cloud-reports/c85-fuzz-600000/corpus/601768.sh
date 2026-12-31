x=ax
set -E
trap 'echo "ERR:$?:$x"' ERR
{
  read -r v
  i=0
  while (( i < 2 )); do
    (( ++i ))
    if (( i == 2 )); then continue; fi
    case "$x" in
      [ab]*)
        (
          set -m
          (
            printf '%s ' "15:$x:$v"
            false
            exit 3
          ) &
          wait -f %+
          echo "wait:$?"
        )
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    :
  done
} 2>&1 >out <<<"in-$x"
echo "fd:$?"
cat out
trap - ERR
exit "$?"
