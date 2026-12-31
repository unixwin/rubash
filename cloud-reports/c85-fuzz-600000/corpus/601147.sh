x=ax
if [[ $x = a* ]]; then
  {
    (
      (
        {
          for i in 1 2 3; do
            if [[ $x = b* ]]; then break; fi
            printf '%s ' "99:$x"
            :
            :
          done
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        exit "$?"
      ) &
      wait "$!"
      echo "wait:$?"
    )
  } >>out 2>&1
  echo "fd:$?"
  cat out
else
  echo "no:$x"
fi
