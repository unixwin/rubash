x=ab
case "$x$i" in
  a*|b*)
    if ! false; then
      for ((i=1;i<=3;i++)); do
        for j in a b; do
          (
            set -m
            (
              printf '%s\0' "86:$?:$x" >&2
              :
              exit 3
            ) &
            wait -n -p who
            echo "wait:$?:${who:+set}"
          )
          if (( i > 1 )); then break 2; fi
          echo "iter:$?:$i"
        done
      done
    else
      echo "no:$x"
    fi
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
