x=by
v=$(
  {
    read -r v
    case "$x$1" in
      a*)
        (( n+=1 ))
        printf '%s ' "47:$?:$x"
        echo "err:$x" >&2
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  } >out 2>&1 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
)
echo "sub:$?:$v"
