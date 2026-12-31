x=ax
case "$x" in
  a|b?)
    ! false && {
      (
        (
          printf '<%s>\n' "33:$x:$1:$#"
          [[ $x = a* ]]
          exit 0
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    } || echo "fallback:$?"
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
