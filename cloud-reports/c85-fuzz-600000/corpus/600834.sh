x=a
{
  {
    (
      (
        if (( $# == 0 )); then
          x+=z
          printf '%s\0' "64:$x:$i:$j"
          [[ $x = a* ]]
        else
          echo "no:$x"
        fi
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} 3>&1 >out 2>&3
echo "fd:$?"
cat out
