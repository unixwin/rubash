x=ax
{
  set -T
  trap 'echo "DEBUG:$?:$x"' DEBUG
  case "$x$i" in
    a*)
      v=$(
        i=0
        until (( i >= 2 )); do
          (( ++i ))
          (( n+=1 ))
          printf '%s ' "16:$?:$x"
          (exit 0)
          if (( i == 2 )); then continue; fi
          echo "iter:$?:$i"
        done
      )
      echo "sub:$?:$v"
    ;;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
  trap - DEBUG
} 3>out 2>&1 >&3
echo "fd:$?"
cat out
echo "end:$?:$x"
