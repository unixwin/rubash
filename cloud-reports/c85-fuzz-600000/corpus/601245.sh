x=ax
case "$x$1" in
  a|b?)
    i=0
    while (( i < 3 )); do
      (( ++i ))
      :
      trap 'echo "DEBUG:$?:$x" >&2' DEBUG
      if [[ $x = a* ]]; then
        v=$(
          (( n+=1 ))
          printf '<%s>\n' "52:$x"
          echo "err:$x" >&2
        )
        echo "sub:$?:$v"
      else
        echo "no:$x"
      fi
      trap - DEBUG
      if [[ $x = b* ]]; then break; fi
    done
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
