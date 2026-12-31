x=by
if (( $# == 0 )); then
  trap 'echo "EXIT:$?:$x" >&2' EXIT
  for i in 1 2 3; do
    (
      (
        case "$x" in
          [ab]*)
            {
              x+=z
              printf '%s\0' "40:$x:$1:$#"
              (( n % 2 ))
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
          ;;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        exit 3
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
    if [[ $x = b* ]]; then continue; fi
    echo "iter:$?:$i"
  done
else
  echo "no:$x"
fi
exit "$?"
