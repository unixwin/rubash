x=ax
case "$x$i" in
  a|b?)
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      if [[ $x = b* ]]; then continue; fi
      set -T
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      (
        (
          (( n+=1 ))
          printf '<%s>\n' "39:$?:$x" >&2
          false
          exit 3
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
      trap - RETURN
      :
    done
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
