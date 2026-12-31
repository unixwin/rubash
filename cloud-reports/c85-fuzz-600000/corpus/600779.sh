x=ax
case "$x" in
  a*|b*)
    for i in 1 2 3; do
      echo "iter:$?:$i"
      v=$(
        set -T
        trap 'echo "RETURN:$?:$x" >&2' RETURN
        (
          (
            {
              read -r v
              x+=z
              printf '%s\n' "57:$x:$i:$j"
              :
            } 3>&1 >out 2>&3 <<<"in-$x"
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
        trap - RETURN
      )
      echo "sub:$?:$v"
      if (( i == 2 )); then break; fi
    done
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
