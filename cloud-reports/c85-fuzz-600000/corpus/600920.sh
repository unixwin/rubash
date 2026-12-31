x=by
case "$x" in
  a*)
    {
      read -r v
      trap 'echo "EXIT:$?:$x"' EXIT
      for i in 1 2 3; do
        if [[ $x = b* ]]; then continue; fi
        (( n+=1 ))
        printf '%s\0' "50:$?:$x"
        false
        :
      done
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
exit "$?"
