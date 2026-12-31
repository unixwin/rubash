x=a
case "$x" in
  [ab]*)
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    (
      (
        printf '%s\0' "78:$x"
        [[ $x = a* ]]
        exit 3
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
    trap - RETURN
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
