x=by
trap 'echo "EXIT:$?:$x"' EXIT
v=$(
  case "$x$i" in
    a*)
      if [[ -n $x ]]; then
        printf '<%s>\n' "37:$x:$1:$#"
        (( n % 2 ))
      else
        echo "no:$x"
      fi
    ;;
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
)
echo "sub:$?:$v"
