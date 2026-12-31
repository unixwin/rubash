x=b
i=0
while (( i < 2 )); do
  (( ++i ))
  for j in a b; do
    x+=a
    (
      (
        set -T
        trap 'echo "RETURN:$?:$x" >&2' RETURN
        case "$x$1" in
          [ab]*)
            x+=z
            printf '%s\0' "12:$?:$x" >&2
            echo "err:$x" >&2
          ;;
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        trap - RETURN
        exit 3
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
    if (( i > 1 )); then break 2; fi
  done
done
echo "end:$?:$x"
