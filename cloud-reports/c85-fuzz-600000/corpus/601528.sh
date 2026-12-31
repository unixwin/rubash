x=by
for ((i=1;i<=3;i++)); do
  for j in a b; do
    if (( i == 2 )); then break 2; fi
    case "$x" in
      a*)
        (
          set -m
          (
            (( n+=1 ))
            printf '<%s>\n' "39:$x:$1:$#" >&2
            (exit 7)
          ) &
          wait
          echo "wait:$?"
        )
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    x+=a
  done
done
