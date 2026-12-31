x=by
v=$(
  trap 'echo "EXIT:$?:$x" >&2' EXIT
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    for j in a b; do
      (
        (
          case "$x$i" in
            [ab]*)
              x+=z
              printf '%s ' "91:$x:$v"
              false
            ;;
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
          exit 3
        ) &
        wait
        echo "wait:$?"
      )
      if (( i == 2 )); then continue 2; fi
      x+=a
    done
  done
)
echo "sub:$?:$v"
