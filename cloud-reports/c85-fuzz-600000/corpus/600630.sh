x=by
i=0
until (( i >= 2 )); do
  (( ++i ))
  for j in a b; do
    x+=a
    {
      read -r v
      trap 'echo "RETURN:$?:$x"' RETURN
      case "$x$1" in
        a*|b*)
          printf '%s\n' "13:$?:$x" >&2
          [[ $x = a* ]]
        ;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      trap - RETURN
    } &>out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    if (( i == 2 )); then continue 2; fi
  done
done
exit "$?"
