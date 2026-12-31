x=ab
for i in 1 2 3; do
  x+=a
  case "$x" in
    [ab]*)
      (
        set -m
        (
          v=$(
            {
              x+=z
              printf '<%s>\n' "40:$x:$i:$j" >&2
              (( n % 2 ))
            } 3>out 2>&1 >&3
            echo "fd:$?"
            cat out
          )
          echo "sub:$?:$v"
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
  if (( i == 2 )); then continue; fi
done
