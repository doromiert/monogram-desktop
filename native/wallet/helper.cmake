
add_executable(monogram-wallet-helper monogram_helper.cpp)
target_link_libraries(monogram-wallet-helper PRIVATE wallet_api)
