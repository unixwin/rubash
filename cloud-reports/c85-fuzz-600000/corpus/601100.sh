x=by
v=$(
  for ((i=1;i<=3;i++)); do
    if [[ $x = a* ]]; then
      (
        set -m
        (
          case "$x" in
            [ab]*)
              x+=z
              printf '%s\n' "59:$x"
              :
            ;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
        ) &
        wait -f %+
        echo "wait:$?"
      )
    else
      echo "no:$x"
    fi
    if (( i > 1 )); then continue; fi
    x+=a
  done
)
echo "sub:$?:$v"
