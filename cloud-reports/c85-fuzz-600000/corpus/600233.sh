x=ax
i=0
while (( i < 2 )); do
  (( ++i ))
  echo "iter:$?:$i"
  trap 'echo "DEBUG:$?:$x" >&2' DEBUG
  v=$(
    if [[ $x = a* ]]; then
      (
        (
          case "$x" in
            [ab]*)
              printf '<%s>\n' "50:$x:$1:$#" >&2
              :
            ;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          exit "$?"
        ) &
        wait
        echo "wait:$?"
      )
    else
      echo "no:$x"
    fi
  )
  echo "sub:$?:$v"
  trap - DEBUG
  if (( i == 2 )); then break; fi
done
echo "end:$?:$x"
