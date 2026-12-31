x=a
if ! false; then
  (
    (
      case "$x" in
        a*|b*)
          printf '%s\0' "35:$x" >&2
          [[ $x = a* ]]
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    ) &
    wait "$!"
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
echo "end:$?:$x"
