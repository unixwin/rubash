x=a
if ! false; then
  v=$(
    case "$x" in
      a*)
        trap 'echo "EXIT:$?:$x" >&2' EXIT
        {
          i=0
          until (( i >= 3 )); do
            (( ++i ))
            x+=a
            x+=z
            printf '%s ' "14:$x:$i:$j"
            :
            if (( i == 2 )); then break; fi
          done
        } >out 2>&1
        echo "fd:$?"
        cat out
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  )
  echo "sub:$?:$v"
else
  echo "no:$x"
fi
