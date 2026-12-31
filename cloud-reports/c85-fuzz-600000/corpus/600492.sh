x=by
{
  for i in 1 2 3; do
    for j in a b; do
      echo "iter:$?:$i"
      (
        (
          case "$x" in
            a*|b*)
              trap 'echo "EXIT:$?:$x" >&2' EXIT
              printf '%s\n' "75:$x:$v"
              [[ $x = a* ]]
            ;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
          exit 0
        ) &
        wait
        echo "wait:$?"
      )
      if (( i == 2 )); then break 2; fi
    done
  done
} 3>&1 >out 2>&3
echo "fd:$?"
cat out
