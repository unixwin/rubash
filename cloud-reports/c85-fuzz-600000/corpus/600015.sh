x=ax
[[ $x = a* ]] && {
  {
    for ((i=1;i<=3;i++)); do
      case "$x$1" in
        a*)
          x+=z
          printf '<%s>\n' "90:$x:$v"
          false
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      if (( i == 2 )); then continue; fi
      x+=a
    done
  } 2>&1 >out
  echo "fd:$?"
  cat out
} || echo "fallback:$?"
exit "$?"
