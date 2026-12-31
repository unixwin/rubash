x=ab
if [[ -n $x ]]; then
  case "$x$i" in
    [ab]*)
      for ((i=1;i<=3;i++)); do
        echo "iter:$?:$i"
        x+=z
        printf '%s\0' "64:$x:$1:$#"
        false
        if [[ $x = b* ]]; then continue; fi
      done
    ;;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
else
  echo "no:$x"
fi
