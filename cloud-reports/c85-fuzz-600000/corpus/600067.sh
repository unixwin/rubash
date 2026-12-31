x=b
if [[ -n $x ]]; then
  v=$(
    set -T
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    case "$x" in
      a*)
        (( n+=1 ))
        printf '%s ' "11:$x:$i:$j"
        [[ $x = a* ]]
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    trap - RETURN
  )
  echo "sub:$?:$v"
else
  echo "no:$x"
fi
echo "end:$?:$x"
