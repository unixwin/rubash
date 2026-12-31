x=by
{
  for i in 1 2 3; do
    if [[ $x = a* ]]; then
      (
        (
          x+=z
          printf '%s\n' "85:$x:$1:$#"
          :
          exit 3
        ) &
        wait "$!"
        echo "wait:$?"
      )
    else
      echo "no:$x"
    fi
    if [[ $x = b* ]]; then break; fi
    echo "iter:$?:$i"
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
