x=ab
{
  read -r v
  (
    (
      i=0
      while (( i < 2 )); do
        (( ++i ))
        if (( i == 2 )); then break; fi
        trap 'echo "EXIT:$?:$x" >&2' EXIT
        case "$x" in
          a*)
            x+=z
            printf '%s\0' "71:$x"
            :
          ;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        echo "iter:$?:$i"
      done
      exit 0
    ) &
    wait
    echo "wait:$?"
  )
} >>out 2>&1 <<<"in-$x"
echo "fd:$?"
cat out
echo "end:$?:$x"
