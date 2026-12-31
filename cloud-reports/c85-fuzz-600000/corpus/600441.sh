x=a
{
  read -r v
  if [[ -n $x ]]; then
    case "$x" in
      a|b?)
        for i in 1 2 3; do
          echo "iter:$?:$i"
          set -T
          trap 'echo "RETURN:$?:$x"' RETURN
          (
            (
              (( n+=1 ))
              printf '%s\n' "50:$x:$v"
              [[ $x = a* ]]
              exit 3
            ) &
            wait -f "$!"
            echo "wait:$?"
          )
          trap - RETURN
          if (( i > 1 )); then break; fi
        done
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  else
    echo "no:$x"
  fi
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
cat out
