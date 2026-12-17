import Darwin
import Foundation

final class IPCClient {
    let socketPath: String

    init(socketPath: String) {
        self.socketPath = socketPath
    }

    func call(_ method: String, params: [String: Any] = [:]) -> [String: Any]? {
        var payload = params
        payload["method"] = method
        guard var data = try? JSONSerialization.data(withJSONObject: payload) else {
            return nil
        }
        data.append(0x0A)

        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { return nil }
        defer { close(fd) }

        var yes: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &yes, socklen_t(MemoryLayout<Int32>.size))

        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let pathBytes = Array(socketPath.utf8CString)
        guard pathBytes.count <= MemoryLayout.size(ofValue: addr.sun_path) else {
            return nil
        }
        withUnsafeMutableBytes(of: &addr.sun_path) { rawBuf in
            rawBuf.copyBytes(from: pathBytes.map { UInt8(bitPattern: $0) })
        }

        let connRes = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sockPtr in
                connect(fd, sockPtr, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard connRes == 0 else { return nil }

        let wrote = data.withUnsafeBytes { rawBuf -> Bool in
            guard let base = rawBuf.baseAddress else { return false }
            var sent = 0
            while sent < data.count {
                let n = write(fd, base.advanced(by: sent), data.count - sent)
                if n <= 0 { return false }
                sent += n
            }
            return true
        }
        guard wrote else { return nil }

        var responseData = Data()
        var buf = [UInt8](repeating: 0, count: 8192)
        while true {
            let n = read(fd, &buf, buf.count)
            if n <= 0 { break }
            responseData.append(buf, count: n)
            if let nl = responseData.firstIndex(of: 0x0A) {
                responseData = responseData.prefix(upTo: nl)
                break
            }
        }

        guard !responseData.isEmpty,
              let obj = try? JSONSerialization.jsonObject(with: responseData) as? [String: Any] else {
            return nil
        }
        return obj
    }
}
