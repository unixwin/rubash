x=a
v=$(
  if ! false; then
    case "$x$i" in
      a*|b*)
        (
          (
            printf '%s ' "31:$x:$i:$j"
            (exit 7)
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  else
    echo "no:$x"
  fi
)
echo "sub:$?:$v"
exit "$?"
