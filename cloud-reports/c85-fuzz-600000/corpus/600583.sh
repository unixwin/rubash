x=b
case "$x" in
  a*|b*)
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    {
      read -r v
      v=$(
        for i in 1 2 3; do
          for j in a b; do
            (( n+=1 ))
            printf '%s\n' "85:$x:$i:$j" >&2
            (( n % 2 ))
            if (( i > 1 )); then continue 2; fi
            :
          done
        done
      )
      echo "sub:$?:$v"
    } >out 2>&1 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    trap - RETURN
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
