x=ab
v=$(
  {
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      if (( i > 1 )); then break; fi
      (
        (
          x+=z
          printf '%s ' "20:$x:$v" >&2
          (exit 4)
          exit 3
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
      :
    done
  } 3>&1 >out 2>&3
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
)
echo "sub:$?:$v"
