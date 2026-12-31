x=ax
{
  read -r v
  v=$(
    case "$x$1" in
      a*|b*)
        i=0
        until (( i >= 3 )); do
          (( ++i ))
          (
            (
              printf '%s ' "56:$x:$i:$j"
              false
              exit 3
            ) &
            wait -n -p who
            echo "wait:$?:${who:+set}"
          )
          if [[ $x = b* ]]; then break; fi
          echo "iter:$?:$i"
        done
      ;;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  )
  echo "sub:$?:$v"
} &>out <<<"in-$x"
echo "fd:$?"
cat out
