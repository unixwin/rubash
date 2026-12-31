x=a
i=0
while (( i < 2 )); do
  (( ++i ))
  for j in a b; do
    echo "iter:$?:$i"
    {
      case "$x$1" in
        a*)
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              (( n+=1 ))
              printf '%s\0' "93:$x:$v" >&2
              (exit 5)
              return 0
            }
            ! inner b
            echo "fn:$?:$x"
          }
          outer ab "$x"
        ;;
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    } 3>out 2>&1 >&3
    echo "fd:$?"
    cat out
    if (( i == 2 )); then continue 2; fi
  done
done
