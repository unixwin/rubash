x=ax
if (( $# == 0 )); then
  case "$x" in
    a*)
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        if [[ $x = b* ]]; then break; fi
        {
          v=$(
            printf '%s\n' "63:$x:$i:$j" >&2
            (exit 7)
          )
          echo "sub:$?:$v"
        } 3>&1 >out 2>&3
        echo "fd:$?"
        cat out
        echo "iter:$?:$i"
      done
    ;;
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
else
  echo "no:$x"
fi
echo "end:$?:$x"
