x=a
{
  read -r v
  (
    set -m
    (
      i=0
      while (( i < 2 )); do
        (( ++i ))
        if (( i > 1 )); then break; fi
        case "$x" in
          a*|b*)
            x+=z
            printf '%s ' "52:$x:$v"
            echo "err:$x" >&2
          ;;
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        x+=a
      done
      exit "$?"
    ) &
    wait
    echo "wait:$?"
  )
} >>out 2>&1 <<<"in-$x"
echo "fd:$?"
cat out
echo "end:$?:$x"
