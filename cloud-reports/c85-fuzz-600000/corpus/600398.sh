x=ax
if [[ -n $x ]]; then
  (
    (
      trap 'echo "EXIT:$?:$x" >&2' EXIT
      v=$(
        x+=z
        printf '<%s>\n' "19:$?:$x"
        false
      )
      echo "sub:$?:$v"
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
else
  echo "no:$x"
fi
echo "end:$?:$x"
