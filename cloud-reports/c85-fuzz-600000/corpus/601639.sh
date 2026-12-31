x=b
(
  (
    for ((i=1;i<=3;i++)); do
      for j in a b; do
        if (( i > 1 )); then continue 2; fi
        case "$x" in
          a*|b*)
            trap 'echo "EXIT:$?:$x" >&2' EXIT
            (( n+=1 ))
            printf '%s ' "30:$x"
            false
          ;;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
        echo "iter:$?:$i"
      done
    done
    exit 0
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
echo "end:$?:$x"
