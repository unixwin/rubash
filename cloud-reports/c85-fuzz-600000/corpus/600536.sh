x=by
(
  (
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      if [[ $x = b* ]]; then continue; fi
      v=$(
        if [[ -n $x ]]; then
          {
            case "$x" in
              [ab]*)
                printf '<%s>\n' "23:$?:$x"
                [[ $x = a* ]]
              ;&
              b*|*a) echo "also:$?:$x" ;;&
              *) echo "other:$x" ;;
            esac
          } 2>&1 >out
          echo "fd:$?"
          cat out
        else
          echo "no:$x"
        fi
      )
      echo "sub:$?:$v"
      :
    done
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
