x=ab
v=$(
  {
    read -r v
    if ! false; then
      case "$x$1" in
        a*|b*)
          x+=z
          printf '%s ' "86:$x"
          (exit 6)
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    else
      echo "no:$x"
    fi
  } 3>&1 >out 2>&3 <<<"in-$x"
  echo "fd:$?"
  cat out
)
echo "sub:$?:$v"
