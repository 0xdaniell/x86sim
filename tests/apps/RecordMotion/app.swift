// Visible frame IDs for tests/ax/record_motion.py. Tap anywhere to change direction.
import UIKit

@main
final class App: UIResponder, UIApplicationDelegate {
    func application(_ app: UIApplication, configurationForConnecting session: UISceneSession,
                     options: UIScene.ConnectionOptions) -> UISceneConfiguration {
        let config = UISceneConfiguration(name: nil, sessionRole: session.role)
        config.delegateClass = Scene.self
        return config
    }
}

final class Scene: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?
    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions) {
        guard let ws = scene as? UIWindowScene else { return }
        let w = UIWindow(windowScene: ws)
        w.rootViewController = Motion()
        w.makeKeyAndVisible()
        window = w
    }
}

final class Motion: UIViewController {
    private let bits = (0..<16).map { _ in UIView() }
    private let bar = UIView()
    private var tick: UInt16 = 0
    private var direction: CGFloat = 1
    private var link: CADisplayLink?

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        // 18 cells at y = 120 pt. White and black references then 16 bits, low bit first.
        let reference = UIView(frame: CGRect(x: 21, y: 120, width: 20, height: 20))
        reference.backgroundColor = .white
        view.addSubview(reference)
        for (i, bit) in bits.enumerated() {
            bit.frame = CGRect(x: 61 + 20 * i, y: 120, width: 20, height: 20)
            view.addSubview(bit)
        }
        bar.frame = CGRect(x: 0, y: 200, width: 32, height: 300)
        bar.backgroundColor = .systemOrange
        view.addSubview(bar)
        view.addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(reverse)))
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        guard !ProcessInfo.processInfo.arguments.contains("--still") else { return }
        let timer = CADisplayLink(target: self, selector: #selector(frame))
        timer.preferredFramesPerSecond = 60
        timer.add(to: .main, forMode: .common)
        link = timer
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        link?.invalidate()
        link = nil
    }

    @objc private func reverse() { direction *= -1 }

    @objc private func frame() {
        tick &+= 1
        for (i, bit) in bits.enumerated() {
            bit.backgroundColor = tick & (1 << i) == 0 ? .black : .white
        }
        let width = view.bounds.width - bar.bounds.width
        bar.frame.origin.x = (width + bar.frame.origin.x + 4 * direction).truncatingRemainder(dividingBy: width)
    }
}
