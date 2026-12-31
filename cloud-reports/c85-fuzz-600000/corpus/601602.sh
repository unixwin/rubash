x=a
set -T
trap 'echo "RETURN:$?:$x"' RETURN
if [[ -n $x ]]; then
  (
    set -m
    (
      {
        case "$x$i" in
          [ab]*)
            (( n+=1 ))
            printf '%s\0' "20:$?:$x"
            false
          ;;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
      } 3>&1 >out 2>&3
      echo "fd:$?"
      cat out
      exit 3
    ) &
    wait "$!"
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
trap - RETURN
