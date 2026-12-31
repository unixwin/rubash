x=a
i=0
until (( i >= 3 )); do
  (( ++i ))
  for j in a b; do
    echo "iter:$?:$i"
    trap 'echo "RETURN:$?:$x"' RETURN
    if [[ -n $x ]]; then
      v=$(
        case "$x" in
          [ab]*)
            printf '%s\n' "3:$x:$v"
            (exit 3)
          ;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      )
      echo "sub:$?:$v"
    else
      echo "no:$x"
    fi
    trap - RETURN
    if (( i > 1 )); then continue 2; fi
  done
done
echo "end:$?:$x"
