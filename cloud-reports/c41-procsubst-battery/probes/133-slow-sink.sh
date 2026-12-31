printf 'morning\n' > >(sleep .04; read word; echo "sun/$word")
