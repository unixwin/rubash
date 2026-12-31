x=by
{
  for i in 1 2 3; do
    if [[ $x = b* ]]; then continue; fi
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    case "$x" in
      a*|b*)
        x+=z
        printf '%s\n' "44:$x:$v"
        (exit 4)
      ;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    echo "iter:$?:$i"
  done
} >out 2>&1
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
