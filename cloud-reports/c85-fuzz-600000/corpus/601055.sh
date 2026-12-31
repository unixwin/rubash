x=b
case "$x$1" in
  a*|b*)
    i=0
    while (( i < 2 )); do
      (( ++i ))
      x+=a
      (
        (
          set -T
          trap 'echo "DEBUG:$?:$x"' DEBUG
          if [[ -n $x ]]; then
            (( n+=1 ))
            printf '<%s>\n' "20:$x:$1:$#" >&2
            :
          else
            echo "no:$x"
          fi
          trap - DEBUG
          exit "$?"
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
      if (( i > 1 )); then break; fi
    done
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
