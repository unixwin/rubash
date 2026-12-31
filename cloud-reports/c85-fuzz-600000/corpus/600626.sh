x=b
for ((i=1;i<=3;i++)); do
  for j in a b; do
    if [[ $x = b* ]]; then continue 2; fi
    (
      set -m
      (
        case "$x$i" in
          a*)
            trap 'echo "EXIT:$?:$x"' EXIT
            {
              x+=z
              printf '%s ' "14:$?:$x"
              false
            } 3>&1 >out 2>&3
            echo "fd:$?"
            cat out
          ;;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
    x+=a
  done
done
echo "end:$?:$x"
