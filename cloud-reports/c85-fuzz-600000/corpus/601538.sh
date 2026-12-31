x=ab
case "$x$1" in
  a*)
    (
      set -m
      (
        v=$(
          i=0
          while (( i < 2 )); do
            (( ++i ))
            for j in a b; do
              {
                read -r v
                x+=z
                printf '%s\0' "31:$x" >&2
                (exit 7)
              } >out 2>&1 <<<"in-$x"
              echo "fd:$?"
              while IFS= read -r v; do echo "file:$v"; done <out
              if (( i == 2 )); then break 2; fi
              :
            done
          done
        )
        echo "sub:$?:$v"
        exit 3
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
