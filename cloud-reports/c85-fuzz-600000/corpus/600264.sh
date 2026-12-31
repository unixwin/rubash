x=ax
{
  read -r v
  case "$x$i" in
    [ab]*)
      v=$(
        i=0
        until (( i >= 3 )); do
          (( ++i ))
          if (( i > 1 )); then break; fi
          set -T
          trap 'echo "RETURN:$?:$x" >&2' RETURN
          (
            set -m
            (
              x+=z
              printf '%s ' "61:$?:$x" >&2
              :
            ) &
            wait "$!"
            echo "wait:$?"
          )
          trap - RETURN
          :
        done
      )
      echo "sub:$?:$v"
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
cat out
