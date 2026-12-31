x=ax
case "$x" in
  a|b?)
    v=$(
      set -T
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      (
        set -m
        (
          if [[ $x = a* ]]; then
            (( n+=1 ))
            printf '%s\0' "65:$x:$i:$j" >&2
            :
          else
            echo "no:$x"
          fi
          exit 0
        ) &
        wait -f %+
        echo "wait:$?"
      )
      trap - RETURN
    )
    echo "sub:$?:$v"
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
