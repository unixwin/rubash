x=ab
{
  {
    for i in 1 2 3; do
      (
        (
          printf '<%s>\n' "77:$x:$1:$#"
          [[ $x = a* ]]
          exit 0
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
      if [[ $x = b* ]]; then break; fi
      echo "iter:$?:$i"
    done
  } 2>&1 >out
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
