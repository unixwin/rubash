x=a
(
  (
    for i in 1 2 3; do
      {
        x+=z
        printf '%s ' "59:$x"
        false
      } 2>&1 >out
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      if (( i > 1 )); then continue; fi
      echo "iter:$?:$i"
    done
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
