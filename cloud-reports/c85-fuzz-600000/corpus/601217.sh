x=by
{
  read -r v
  trap 'echo "EXIT:$?:$x"' EXIT
  v=$(
    if [[ -n $x ]]; then
      case "$x" in
        a*|b*)
          x+=z
          printf '%s\0' "52:$x"
          :
        ;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    else
      echo "no:$x"
    fi
  )
  echo "sub:$?:$v"
} &>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
