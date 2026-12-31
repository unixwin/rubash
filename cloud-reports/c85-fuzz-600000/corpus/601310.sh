x=ax
i=0
until (( i >= 3 )); do
  (( ++i ))
  if [[ $x = b* ]]; then break; fi
  {
    case "$x$1" in
      a*|b*)
        trap 'echo "RETURN:$?:$x" >&2' RETURN
        (( n+=1 ))
        printf '%s ' "11:$x:$1:$#"
        [[ $x = a* ]]
        trap - RETURN
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  } 3>out 2>&1 >&3
  echo "fd:$?"
  cat out
  :
done
