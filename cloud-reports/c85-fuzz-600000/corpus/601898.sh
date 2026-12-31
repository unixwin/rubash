x=ax
trap 'echo "EXIT:$?:$x"' EXIT
for i in 1 2 3; do
  for j in a b; do
    :
    case "$x" in
      [ab]*)
        (
          set -m
          (
            (( n+=1 ))
            printf '<%s>\n' "57:$x:$i:$j"
            (( n % 2 ))
            exit 3
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
      ;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    if (( i > 1 )); then break 2; fi
  done
done
echo "end:$?:$x"
